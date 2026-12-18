# Nana Imut

Nana Imut is a private watch-together app for exactly two people. Two paired phones watch the same video in sync, with chat and reactions, while every feature is end-to-end encrypted. A small host program runs on a home laptop only during a session and is reached through a private tunnel address. The app is not public: only the two paired devices can pass the host gate, and everyone else receives one identical generic rejection.

## Workspace layout

- `crates/nana-core` — shared protocol types: protocol version, handshake/pairing/login/MLS messages, the signed challenge message, verification words, and hex helpers.
- `crates/nana-host` — the host backend. An axum server bound to `127.0.0.1:8788` by default that enforces the device gate, holds the two accounts, runs pairing windows, and relays end-to-end encrypted MLS payloads it cannot read.
- `crates/nana-client` — the client library used by the phone app later: device keypair handling, handshake/pairing/login flows, the local PIN guard, and the OpenMLS party used for group encryption.

## Running the tests

```sh
cargo test --workspace
```

## Running the host

```sh
cargo run -p nana-host
```

The host reads `NANA_BIND` (default `127.0.0.1:8788`) and `NANA_DB` (default `nana-host.db`) from the environment.

Host-local control commands (the graphical host UI arrives in a later milestone and calls the same library functions):

```sh
cargo run -p nana-host -- pairing-window
cargo run -p nana-host -- reset-password <username>
```

`pairing-window` prints a fresh 6-digit pairing code (valid 5 minutes). `reset-password` prints a one-time password reset code for the named account. `fcm-key set` reads a Google service account JSON from stdin and stores it for push notifications; `fcm-key status` and `fcm-key clear` report and remove it (see the M5 section).

The `pair <device-public-key-hex>` command from M0 remains only as a development/test seed that allowlists a device key without an account. Real devices never use it: they register through a pairing window, which creates their account. A seeded device can pass the gate but cannot log in, pair, or use account endpoints.

## Milestone M0 scope

M0 is the foundation only: the protocol handshake, the device gate, session tokens, rate limiting, and one authenticated endpoint proving the gate end to end.

## Milestone M1 scope

M1 adds pairing, accounts, sessions bound to account and device, the client PIN model, and the OpenMLS end-to-end backbone with the host as a blind delivery service.

### Pairing

- The host opens one pairing window at a time: a 6-digit code valid for 5 minutes, stored salted and hashed, compared in constant time. Five failed attempts invalidate the window.
- A new device submits the code, its Ed25519 device public key, a username, a password, and a display name. The host enforces at most two accounts and at most two active devices, stores the password as an Argon2id hash, and registers the device key.
- After pairing, both phones derive the same four verification words from the host identity key and both device public keys (SHA-256 over a domain string, host key, and the two sorted device keys; each digest byte selects one of 256 embedded words). The couple compares the words over their call. The host stores nothing about the words.
- Device replacement reuses the same flow: inside a fresh pairing window, the account password plus a new device key revokes every old device of the account immediately and invalidates their sessions.

### Accounts and sessions

- The device gate runs first (Ed25519 challenge, as in M0) and yields a device session. Login then exchanges username and password for an account session bound to both the account and the device. A device can only log in to its own account.
- Unknown username and wrong password return the identical generic error, and unknown users still run an Argon2id verification against a dummy hash to blunt timing differences.
- Every failure on every endpoint returns the same `403 {"error":"request rejected"}` body.
- Rate limits are keyed on the submitted device public key (plus a global cap), not on the TCP peer address, because behind the tunnel every peer looks local. Forwarded headers are never trusted.
- Password reset is partner-assisted: an authenticated partner requests a one-time 6-digit code (10-minute expiry, five attempts) for the other account and reads it over their call; the locked account completes the reset from its own paired device, which invalidates all of its sessions. The host-local `reset-password` command issues the same kind of code.
- Profile data (display name and avatar, capped at 256 KiB) is stored on the host as plain account metadata in M1 so accounts are usable before the encrypted sync engine exists. The columns are opaque-friendly (`avatar` is a blob), and M2 moves profile sync into MLS payloads so the host stops seeing profile content.

### PIN model (client library)

- The PIN never leaves the phone. The client stores an Argon2id hash of the PIN plus a failure counter and lock timestamp, serializable so the app can persist it.
- Five wrong attempts lock the PIN for one hour; a correct PIN resets the counter; an expired lock clears itself.
- Partner PIN reset: the partner's authenticated session asks the host to issue a one-time code bound to the locked account. The locked device proves device-gate possession, submits the code, and only then sets a new PIN locally. The host stores only a salted hash of the code and never sees either PIN.
- Typing `51626` on the PIN pad to open the hidden menu is a UI behaviour; the library exposes the verify/lockout primitives and the app wires the trigger in the UI milestone.

### OpenMLS delivery

- Each device holds an MLS identity (OpenMLS 0.9.2, RustCrypto provider, `MLS_128_DHKEMX25519_AES128GCM_SHA256_Ed25519`) and uploads key packages to the host. Fetching the partner key package consumes it (single use).
- The host relays Welcome, commit, and application messages as opaque ciphertext blobs in per-account queues. It stores bytes only and cannot read them; the test suite scans the host database file for plaintext markers to prove this.
- `MlsParty::exporter_secret` derives the per-room media key material (label `nana-imut media key v1`) that later milestones use for encrypted media chunks. Both members derive identical secrets at the same epoch.
- MLS state currently lives in the provider's in-memory storage. Persisting group state across app restarts (a durable storage provider) is required before the phone UI ships and is tracked for the sync milestone. (Superseded by M2: durable rusqlite storage.)

## Milestone M2 scope

M2 is the sync engine: everything the two phones need to watch together in sync, chat, and react, with all content inside OpenMLS application payloads. Media itself is not streamed yet (M3 local files, M4 YouTube); queue items are abstract descriptors (`Local { file_id }`, `Youtube { video_id }`).

### Sync protocol (nana-core)

- Every feature rides one versioned, postcard-serialized envelope inside MLS application messages: `SyncEnvelope { version, sender_account_id, seq, lamport, body }`. Bodies: session invite/join/end, playback state, queue add/remove/move, skip request/approve/decline, reaction, presence heartbeat, chat text, chat voice note, profile update, resume point.
- Ordering: `seq` is monotonic per sender and receivers drop duplicates and stale envelopes. Playback state additionally uses last-writer-wins on `(lamport, sender)`, so concurrent controls from both phones converge deterministically. Chat display order is `(lamport, sender, client_msg_id)` on both phones.
- The host clock is the time authority. `PlaybackState` carries `host_ts_ms`; each client estimates its offset to the host with minimum-RTT sampling of `GET /time` and computes the shared position from the snapshot.

### Playback sync

- Drift correction thresholds: under 300 ms ignored; 300 ms to 1.5 s corrected by a smooth rate factor clamped to 0.95x-1.05x of the shared rate; over 1.5 s hard seek to the shared position. A buffering phone is never corrected while buffering and catches up to the shared position when it recovers; the partner is never paused.
- Both partners control playback. Skip to the next item requires both partners: one requests (30-second expiry), the other approves or declines. The first terminal decision wins; double approvals and approvals after expiry are ignored. The approver advances and broadcasts the new playback state; the requester advances on receipt.
- Sessions: one partner starts, the partner receives an invite and joins. A per-session key is derived from the MLS exporter secret with the session id as context and discarded when the session ends. If both partners start a session at the same time, the lexicographically smaller session id wins and the other side yields to an invite. Either partner can end the session. The inviter rebroadcasts the current playback state when the partner joins.
- Resume points are client-side state: each phone persists the position per item, saves it on pause and session end, and exchanges `ResumePoint` messages at session start with last-writer-wins on `(lamport, sender)`. The host stores no resume data.
- The queue is replicated state on both phones: adds carry a deterministic order key, removals are tombstones (a remove that arrives before its add still wins), and moves are last-writer-wins per item. Either partner can remove the other's items.

### Chat, voice notes, blobs

- Chat text travels as MLS payloads and is kept in each phone's local database. Messages composed while the host is unreachable wait in a persisted client outbox and flush in compose order on reconnect.
- Voice notes and oversized avatars use an encrypted blob relay. The client encrypts with ChaCha20-Poly1305 under a per-blob key derived from a blob root secret (an MLS exporter secret captured when the group is formed and persisted, so later MLS epochs cannot break old blobs) plus the blob id. The nonce travels inside the MLS message, never to the host. The host stores ciphertext only (8 MiB cap, at most 128 undelivered blobs per recipient), serves a blob only to the recipient account, and the recipient deletes it after a successful download and local persist.
- The MLS inbox is ack-based: fetching does not delete. The client decrypts into a persisted journal, applies envelopes in inbox order, persists engine state, then acks. A crash anywhere in that sequence redelivers safely without losing or double-applying messages. MLS forward secrecy means a redelivered ciphertext may no longer decrypt; the journal plus per-sender sequence dedupe make that case safe.

### Presence and profiles

- Presence is metadata the host inevitably observes: every authenticated request updates the account's `last_seen_ms`, and `GET /presence` reports whether the partner was seen inside the presence window (45 seconds by default). Clients also exchange `PresenceHeartbeat` MLS payloads every 15 seconds while the app is open, so the partner sees liveness end-to-end as well. "Online" means the partner app is open and polling.
- Profile sync moved into MLS payloads (`ProfileUpdate` with inline avatar up to 256 KiB, blob relay above that). The M1 host profile endpoints remain working as a legacy bootstrap (the pairing-time display name and avatar), but the M2 client never writes profile content to the host; the test suite scans the host database to prove MLS profile updates leave no plaintext behind.

### Durable client storage

- `MlsParty` now runs on a rusqlite-backed OpenMLS `StorageProvider` (same key/value semantics as the reference in-memory provider, stored in a `mls_kv` table). Group state, signer, and key packages survive restarts; the engine snapshot (queue, chat, outbox, resume points, profiles, journal) persists in the same database file. The M1 in-memory constructor remains for tests.

## Milestone M3 scope

### Host library

- Videos live in the host video folder (`NANA_VIDEO_DIR`, default `C:\nanaimut` on Windows and `./nanaimut` elsewhere). The scanner walks the folder recursively for video extensions (mp4, mkv, webm, mov, avi, m4v, ts, wmv, flv, mpg, mpeg, 3gp) and indexes them in rusqlite. A file id is the first 16 bytes of SHA-256 over `relative path + size + mtime`, so ids are stable across rescans and change when the file changes. Metadata (duration, dimensions, video/audio codecs) comes from ffprobe; without ffprobe the entry keeps an unknown duration and is treated as needing transcode. Rescans report added/removed/updated counts and delete cached thumbnails/transcodes of vanished files.
- ffmpeg/ffprobe are located in this order: `NANA_FFMPEG`/`NANA_FFPROBE` environment override, a binary next to the host executable, then `PATH`. The binary itself is bundled by the M5 installer, not this repository.
- Thumbnails are ffmpeg frames at about 10% of the duration (5s fallback, then 1s, then 0s), scaled to 320px wide JPEGs cached under the cache dir (`NANA_CACHE_DIR`). They are generated during scans and lazily on request.
- Account-authenticated APIs: `GET /library`, `GET /library/status`, `POST /library/rescan`, `POST /library/add` (`{source_path, move}` for the future host picker; the source must be an existing video file, the destination is always the file name inside the video folder, existing destinations are rejected, and `move` deletes the source after a successful copy), and `GET /library/{file_id}/thumbnail`. Host subcommands `library-scan`, `library-status`, and `library-add <path> [--move]` expose the same operations locally.

### Key trust model for media and thumbnails

- The host owns the video files, so it necessarily holds plaintext media. What encryption protects here is the path: Cloudflare and the network only ever see ciphertext, and no key material is ever persisted by the host.
- Per-session media key: both phones derive it independently from the MLS exporter secret with label `nana-imut media key v1` and the session id as context. The session creator uploads it to the host over the gated account channel at session start (`POST /media/session-key`). The host keeps it in memory only, bound to the session id, with a 12-hour expiry; `DELETE /media/session-key` (either partner) or expiry or a host restart destroys it. Only one media session is active at a time. If a chunk or manifest request is rejected because the host lost the key (restart), the client re-uploads the same derived key once and retries.
- Library key for thumbnails: derived the same exporter way with label `nana-imut library key v1` and a fixed context, uploaded by a phone when the MLS group is established and again at session start (`POST /library/key`), held in host memory only. Thumbnail responses are ChaCha20-Poly1305 ciphertext (random 12-byte nonce prepended, file id as associated data); thumbnails are never served as plaintext, even outside a session.
- Anyone who controls the host machine itself can read the video files directly; that is inherent to the laptop-host design and unchanged by this layer. The host never derives keys itself and never learns MLS secrets beyond the two uploaded keys.

### Chunk streaming

- `GET /media/{file_id}/manifest` reports total size, chunk size (1 MiB, safely under tunnel per-request limits), chunk count, duration, codecs, transcode state (`ready`, `transcoding`, `needed`, `failed`), and stream format (`original` or `mp4`). Both manifest and chunks require an active media session.
- `GET /media/{file_id}/chunk/{n}` returns ChaCha20-Poly1305 ciphertext of that 1 MiB slice. The nonce is deterministic: first 12 bytes of SHA-256 over `nana-imut media nonce v1 + session id + file id + chunk index`; associated data binds session id, file id, and chunk index. Nonce uniqueness per key holds because the key rotates every session and each (file, index) pair has exactly one plaintext under a session key. Seeking is just fetching the needed chunks. Out-of-range chunks and every other failure return the identical generic 403. Media endpoints have their own per-account rate limit (1200/minute by default).
- Transcode policy: H.264 video with AAC/MP3/no audio in an MP4/M4V container streams as-is. Compatible codecs in another container (for example H.264+AAC in MKV) take a remux-only fast path (`-c copy`, faststart). Everything else transcodes asynchronously to H.264/AAC MP4 with faststart into the cache; the manifest reports `transcoding` until the file is ready, `failed` on error (a retry is allowed after 60 seconds). The H.264 encoder is probed from `ffmpeg -encoders` in the order libx264, libopenh264, mpeg4; the M5 bundle must ship an ffmpeg with a real H.264 encoder (the pinned LGPL build has no libx264, so libopenh264 availability decides the final quality there).

### Client media engine

- `MediaEngine` fetches the manifest, downloads chunks, verifies AEAD on every chunk (a failed verification refetches once, then errors), and caches ciphertext on disk exactly as received, so the cache is encrypted at rest. The cache cap is configurable (512 MiB default) with LRU eviction by a monotonic access counter; cached chunks are served without touching the host. Chunks cached under an older session key fail verification and are transparently refetched.
- A token-guarded local proxy on `127.0.0.1` (ephemeral port, random 128-bit token in the path) serves the decrypted stream with HTTP Range support (206, suffix ranges, HEAD) for the future WebView/Media3 player; wrong tokens get a plain 404. While serving, it prefetches a window of chunks ahead of the playhead.
- `SyncEngine` integration: starting a session uploads the media and library keys; joining derives them locally; `set_item` with a local item (or a partner playback update landing on one) prepares the media session, triggers transcode via the manifest, and prefetches chunks around the shared/resume position. Ending a session deletes the key on the host. Local playback resume uses the M2 resume points unchanged.
- Real-phone decode (Media3/WebView behavior, background playback) remains unproven until the device gate; the proxy contract is covered by tests with a plain HTTP client.

## Milestone M4 scope

M4 adds YouTube: host-side search and link resolution through the YouTube Data API v3, and a client sync adapter that drives the official IFrame embed player (wired to the WebView in M5) with the same sync rules as local media. No real API calls happen in tests or CI; the suite runs against a local mock of the API.

### Host YouTube service

- The API key lives on the host only. It is stored in a `youtube-api-key` file next to the host database (created with owner-only `0600` permissions on Unix), or supplied through `NANA_YOUTUBE_API_KEY`. Host-local commands: `nana-host youtube-key set` reads the key from stdin (never from argv, never echoed) and `nana-host youtube-key status` prints only `configured` or `not configured`. The key is never logged, never stored in the database, and never returned by any endpoint; upstream error bodies and transport errors are mapped to fixed reason codes without formatting, so the key cannot leak through an error message. `GET /youtube/status` reports only `{configured: bool}`.
- The upstream base URL is configurable (`NANA_YOUTUBE_BASE_URL`, default `https://www.googleapis.com/youtube/v3`) so tests run against a mock. The HTTP client is reqwest 0.13 (rustls) with a 10-second timeout.
- `POST /youtube/search {query, page_token?}` normalizes the query (trimmed, whitespace-collapsed, lowercased) and caches by normalized query plus page token for 1 hour in rusqlite; a cache hit makes zero upstream calls. On a miss it calls `search.list` (`part=snippet`, `type=video`, `maxResults=25`, `safeSearch=none` to mirror normal YouTube) and then one batched `videos.list` (`part=snippet,contentDetails,status`, up to 50 ids) for durations, embeddability, and region restrictions. Videos that vanish between the two calls (deleted or private) are dropped from results. Durations are parsed from ISO 8601 to milliseconds; live and upcoming streams report `duration_ms: null` with `is_live` set for live broadcasts. Region blocking is computed against the host region (`NANA_YOUTUBE_REGION`, default `ID`): a video is blocked when the region is in its blocked list, or when an allowed list exists and does not contain the region.
- `POST /youtube/resolve {url_or_id}` parses bare 11-character ids and every common URL form (`watch?v=`, `youtu.be/`, `/shorts/`, `/live/`, `/embed/`, `/v/`, `music.youtube.com`, `youtube-nocookie.com`, with or without scheme) and returns the same metadata shape as search. Video metadata is cached per video id for 24 hours; not-found results are negative-cached for 1 hour so repeat lookups of deleted videos cost no quota.
- Quota model (verified 2026-12-19): `search.list` draws from a 100-call/day search bucket and other endpoints share 10,000 units/day, resetting at midnight Pacific. The host tracks both counters per Pacific day in rusqlite (the Pacific date, including US daylight-saving transitions, is computed locally without a timezone database). Search calls count against the search bucket and conservatively against units; `videos.list` counts one unit per batched call. When the search bucket is exhausted the host serves the stale cached response marked `stale: true` when one exists, and otherwise returns a typed quota error. An upstream `quotaExceeded` response marks the bucket exhausted locally so the host stops calling upstream for the rest of the day.
- Typed versus generic errors: unauthenticated, forged, device-only, rate-limited, and malformed requests always receive the identical generic `403 {"error":"request rejected"}` on YouTube endpoints exactly as everywhere else, including while quota is exhausted. Only a well-formed request from an authenticated paired account can receive a typed domain outcome, returned as HTTP 200 with one of `{"error":"quota"}`, `{"error":"upstream"}`, `{"error":"not_configured"}`, or `{"error":"not_found"}`. An unparseable link or query stays generic even for authenticated accounts: malformed input is indistinguishable, while quota and upstream states are legitimate app states the UI must render differently from an auth failure. The internal reason is also written to the host log as a bare reason code.

### Client YouTube sync

- `nana-client` gains `youtube_search`, `youtube_resolve`, and `youtube_status` calls with a typed `YoutubeError`, and `SyncEngine::add_queue_youtube` builds queue items whose snapshot (title and duration on the queue item, plus channel, thumbnail URL, embeddable, region-blocked, and live flags on the item kind) replicates over MLS so the queue renders without extra fetches. The sync protocol gains `ItemEnded { session_id, item_id, ended_seq }`.
- `YoutubeAdapter` drives any `YoutubePlayer` (load/play/pause/seek/rate commands, state and event polling). M5 implements the trait over the IFrame API through the Dioxus/WebView JavaScript bridge (`loadVideoById`, `playVideo`, `pauseVideo`, `seekTo`, `setPlaybackRate`, `getCurrentTime`, `onStateChange`, `onError`); M4 tests use a virtual player. The adapter maps player-originated play/pause/seek to engine broadcasts with host-clock timestamps (command echoes are suppressed by tracking the expected state; seeks are detected from position jumps over 2 seconds while playing or paused), and applies the shared playback state through the M2 drift correction: rate adjustment picks the nearest player-supported rate and falls back to a seek when the player cannot express the correction rate.
- Buffering never pauses the partner: while the local player buffers, correction is suspended, and on recovery the adapter seeks to the shared position. Natural end broadcasts `ItemEnded`; both phones compute the next item from the replicated queue, and advancement is exactly-once because the ended mark is keyed by `(item_id, ended_seq)` where `ended_seq` is the lamport of the playback state that installed the item, so simultaneous ends, duplicate deliveries, and stale ends from a replayed item cannot double-advance. Ending the last item stops playback and leaves the session alive. The ended item's resume point resets to zero; the next item starts at its own resume point.
- Embed-disabled or region-blocked items, and player errors 101/150 (embed restricted) or 100 (not found or private), surface as the client state `OutOfLuck` with the exact message `You're out of luck`. The session stays alive and the pair can skip past the item with the normal both-approval skip.
- Screen-off behavior is honest about embed limits: `on_hidden` pauses the local embed without broadcasting a pause (the partner keeps playing), and `on_visible` seeks to the shared position and resumes if the shared state is playing. Local files keep full background playback through the M3 media engine; YouTube cannot, because the official embed pauses when the page is hidden.
- Resume points from M2 apply unchanged: a YouTube item loads at the shared position, which at session start is the saved resume point.

### M4 provisional choices and unproven areas

- The host region defaults to `ID` and is configurable; the real region outcome also depends on the phone's network at playback time, which only a device test can prove.
- Real search quality, IFrame behavior inside the Android WebView (autoplay policies, rate snapping, error codes in practice), and live-stream edge behavior remain unproven until the real API key and devices are used at the M5 device gate.
- A user seek issued while the player is buffering is absorbed by the catch-up seek on recovery rather than broadcast; M5 can refine this once real player event timing is observable.

## Milestone M5 scope (Workstream C: FCM, signing, CI releases)

M5 Workstream C adds push wake-up through Firebase Cloud Messaging, the
release signing pipeline, and the release CI jobs. The phone app
(Workstream A) and the host UI/installer (Workstream B) build on the
contracts below.

### Host FCM sender

- The host sends FCM HTTP v1 messages for project `nana-imut-37a2b`.
  Every message is data-only: `message.fid` targets one phone and
  `message.data` is exactly `{"type": "mls" | "presence", "v": "1"}`
  with Android priority `HIGH`. No notification title, body, chat text,
  or invite content ever travels through FCM; the phone wakes, syncs
  its MLS inbox, decrypts locally, and builds the local notification
  from decrypted state. Chat versus watch-invite is decided on the
  phone after decryption, because the host cannot read MLS payloads.
- Triggers: an MLS message queued for an offline partner sends type
  `mls`; a partner presence transition from offline to online sends
  type `presence` to the other partner when that partner is offline.
  Online recipients are skipped because they are already polling.
  Pushes to the same account and type are coalesced with a 5-second
  minimum interval, since one wake syncs the whole inbox.
- Authentication uses a Google service account. The host signs an
  RS256 JWT (`iss` client email, `scope`
  `https://www.googleapis.com/auth/firebase.messaging`, `aud` token
  URL, `kid` private key id, one-hour expiry), exchanges it at the
  OAuth2 token endpoint, caches the access token until shortly before
  expiry, and refreshes it once after a 401 from FCM. Error logs carry
  reason codes only (`token`, `transient`, `permanent`,
  `unauthorized`, `unregistered`); FIDs, tokens, and key material are
  never logged.
- Service account storage mirrors the YouTube key pattern. The JSON is
  validated on import (service-account type, project id match,
  parseable RSA PKCS#8 key, plausible client email and token URI,
  64 KiB cap) and stored as `fcm-service-account.json` next to the
  host database with owner-only `0600` permissions on Unix. It is
  never stored in the database and never returned by any endpoint.
  Host-local commands: `nana-host fcm-key set` reads the JSON from
  stdin, `nana-host fcm-key status` prints only `configured` or
  `not configured`, and `nana-host fcm-key clear` removes it. The
  graphical host UI (Workstream B) calls the same library functions
  (`set_fcm_service_account`, `clear_fcm_service_account`,
  `fcm_configured`) from its settings screen.
- FID registration is bound to the M1 account session (account plus
  device): `POST /fcm/register {fid}` stores one FID per device,
  `DELETE /fcm/register` removes the caller's device registration
  (the app push toggle), and `GET /fcm/status` reports
  `{configured: bool}`. Device replacement deletes the account's FID
  registrations. When FCM answers `UNREGISTERED` (404), the host
  deletes that FID registration; transient failures keep it. All FCM
  endpoint failures return the identical generic 403.
- Upstream URLs are configurable (`NANA_FCM_BASE_URL`,
  `NANA_FCM_TOKEN_URL`, `NANA_FCM_PROJECT_ID`) so tests run against a
  local mock FCM and token server. No real FCM calls happen in tests
  or CI. The mock suite (`crates/nana-host/tests/m5.rs`) covers JWT
  claims and signature, data-only payload shape, FID targeting,
  UNREGISTERED cleanup, token caching and refresh, offline gating,
  debounce, both triggers end to end, registration auth, and the
  `0600` storage round-trip.

### Android FCM bridge

`apps/nana-app/android/` holds the Kotlin bridge for Workstream A:
`NanaMessagingService` receives data messages and enqueues an
expedited WorkManager sync; `NanaSyncWorker` runs the headless Rust
inbox sync (`NanaNative.nativeSyncInbox`, the one bridge addition A
implements in `src/bridge.rs`); `NanaFcm` fetches the Firebase
installation id and delivers it through `nativeFcmToken` for
registration with `NanaClient::fcm_register`; `NanaNotifications`
builds local chat, invite, and presence notifications from decrypted
content. The push toggle unregisters the FID on the host and deletes
the installation id. The now-playing notification stays a local
MediaSession notification and never uses FCM. Full wiring notes,
Gradle dependencies, and the manifest fragment live in
`apps/nana-app/android/README.md`. `apps/nana-app/google-services.json`
(project `nana-imut-37a2b`, package `com.nanaimut.bgt`) is the only
Google file in the repository.

### Signing and releases

- One release keystore holds two aliases, `nana-app` and `nana-host`.
  The keystore, its passwords, and its encrypted backup live outside
  the repository under the local build directory with `0600`
  permissions; `.gitignore` blocks keystores, password files, age
  backups, and `fcm-service-account.json` from ever being committed.
- CI builds unsigned APKs on release tags and publishes them to a
  GitHub pre-release. Signing happens locally with
  `scripts/sign-apk.sh` (zipalign, apksigner sign, apksigner verify),
  followed by `scripts/android-static-check.sh`, which asserts the
  package name, `versionName 1.0.0`, `versionCode 1`, the required
  permissions (INTERNET, POST_NOTIFICATIONS, WAKE_LOCK,
  FOREGROUND_SERVICE, RECORD_AUDIO), and the google-services package
  and project match. Final artifacts are `nana-imut-v1.0.0.apk` and
  `nana-host-v1.0.0.apk` with SHA-256 sums.
- Version 1.0.0 (`versionCode 1`) applies to both APKs and the host;
  the workspace package version is 1.0.0 and app crates inherit it.

### CI release jobs

The `test` and `windows-host` jobs run on every push and pull request
as before. Release jobs run only on `v*` tags and manual dispatch, to
conserve Actions minutes:

- `android-app` bundles `apps/nana-app` with Dioxus, runs the static
  check, uploads the unsigned APK artifact, and publishes it to the
  tag pre-release.
- `android-host` builds `apps/nana-host-app` (package
  `com.nanaimut.host`, locked by Workstream B): Dioxus generates the
  Android project, the Kotlin host glue and `libcloudflared.so` are
  copied in, Gradle assembles the unsigned APK, and the static check
  plus a `libcloudflared.so` presence check run before publishing.
- `windows-installer` builds the host binaries, downloads and
  verifies the pinned cloudflared and ffmpeg bundles, builds the NSIS
  installer `packaging/windows/nana-host.nsi` into
  `NanaHost-Setup.exe`, and publishes it with `NanaHost.exe`.
- `cloudflared-android` cross-compiles cloudflared 2026.12.2 for
  Android arm64 (`GOOS=android GOARCH=arm64`, `libcloudflared.so`)
  and publishes it for the host app bundle.

On a release tag, a missing app crate or installer script fails its
job loudly; on manual dispatch it is skipped with a notice.

### M5 Workstream C provisional choices and unproven areas

- The host APK package name `com.nanaimut.host`, the host app crate
  path `apps/nana-host-app`, the NSIS installer at
  `packaging/windows/nana-host.nsi`, and the cloudflared 2026.12.2
  pin were locked by Workstream B (see the Workstream B section
  below).
- The Dioxus CLI is pinned to 0.7.12 in CI (matching Workstream A's
  Android workflow); the app libraries pin Dioxus 0.7.10, the newest
  published 0.7 crate.
- Real FCM delivery (Doze behavior, FID targeting against the live
  project, notification rendering) and real-device APK behavior remain
  unproven until the service account is imported on a real host and
  the signed APKs run on the two phones.

## Milestone M5 scope (Workstream B: host apps and packaging)

Workstream B turns the host into two installable apps with a German
user interface and no language switch: the Windows Nana Host tray app
and the Android host APK (`com.nanaimut.host`). Both embed the
`nana-host` library through one shared Dioxus UI
(`apps/nana-host-app`), so every host function behaves identically.

### Host runtime (`nana-host` library)

- `runtime::HostRuntime` owns the server lifecycle for the apps:
  start binds `127.0.0.1:8788` (`NANA_BIND`), spawns the axum router
  with graceful shutdown, and starts `cloudflared tunnel run` as a
  child process when a tunnel token is stored. The token travels in
  the `TUNNEL_TOKEN` environment variable, never in argv. Stop sends
  the shutdown signal and kills the cloudflared child.
- One-host guard: before starting, the runtime probes
  `https://6gs819xgsurr3.ouralink.cloud/health`
  (`NANA_PUBLIC_BASE_URL`). The host health endpoint answers with an
  `x-nana-imut-host: 1` header next to `{"status":"ok"}`. A 200
  answer with that fingerprint means another Nana Host is running:
  start is refused and the UI shows the German warning with a
  "Trotzdem starten" override checkbox. A tunnel error (non-200)
  means the other host is off and start proceeds; an unreachable or
  foreign answer warns but allows the start.
- Idle auto-stop: every account-authenticated request (and device
  ping) refreshes the host activity timestamp. The runtime watcher
  stops the server and tunnel after `idle_timeout_secs` (30 minutes
  by default) without activity while no media session is active.
  Starting the server resets the idle baseline.
- Lid-closed behavior: while a session is active (media session, or
  an account seen within five minutes) the Windows host holds
  `SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED |
  ES_AWAYMODE_REQUIRED)` so the laptop keeps serving with the lid
  closed; the hold is released when the session ends or the server
  stops. First-run setup also applies the AC lid policy
  (`powercfg /SETACVALUEINDEX SCHEME_CURRENT SUB_BUTTONS LIDACTION 0`
  plus `/SETACTIVE`), which the installer sets as well.
- Host-local status for the UI comes from
  `HostState::host_status()`: accounts (count and summaries with
  online state), paired devices, session activity, folder and video
  count, YouTube/FCM/tunnel configuration, pairing-window remaining
  seconds, and update availability. The tunnel token is stored as
  `tunnel-token` next to the host database with `0600` permissions
  (CLI: `nana-host tunnel-token set|status|clear`). The Firebase
  service account uses Workstream C's storage API
  (`fcm-service-account.json` next to the database, `0600`); the
  host UI imports it through `set_fcm_service_account`.
- `strings::STRINGS_DE` is the single German string table for the
  whole host surface (90 entries). The UI renders text only from
  this table; tests assert completeness, key phrases, and that no
  English UI text leaks into the table or the app sources.

### Update serving

- `GET /update/manifest` (account-gated) returns
  `{version, apps: [{app, version, sha256, size_bytes}]}` for the
  APKs present in the update directory. `GET /update/apk/{app}`
  serves `nana` or `nana-host` with single-range support (206),
  `ETag` carrying the SHA-256, and the generic 403 for
  unauthenticated, device-only, unknown-app, and missing-file cases.
- Placement: put `nana.apk` (phone app) and `nana-host.apk` (host
  app) into the update directory — `updates/` inside the host data
  directory by default, or `NANA_UPDATE_DIR`. An optional
  `nana.version` / `nana-host.version` text file overrides that
  app's version string; otherwise the host version applies. Hashes
  are cached by file size and mtime, so replacing an APK refreshes
  the manifest. CLI: `nana-host update-status` prints the manifest.

### Windows Nana Host

- Dioxus desktop tray app: closing the window hides it to the tray;
  the tray menu offers Öffnen, Server starten, Server stoppen, and
  Beenden. The window shows server/tunnel/folder/device/account/
  session status, start/stop with the one-host override, the pairing
  code with countdown, accounts with partner password reset, the
  video list with thumbnails, add-video via file dialog with
  move/copy into the video folder, and settings for the tunnel
  token, YouTube API key, and Firebase service account import.
- Data lives under `%LOCALAPPDATA%\NanaHost` (`NANA_DATA_DIR`
  overrides): database, secrets, cache, and the `updates` folder.
  Videos live in `C:\nanaimut`.
- Packaging is direct NSIS (`packaging/windows/nana-host.nsi`,
  makensis in CI) rather than cargo-packager, because the installer
  must create `C:\nanaimut`, set the AC lid policy, and lay out the
  bundled binaries exactly. The CI `windows-installer` job
  downloads cloudflared 2026.12.2 (SHA-256 pinned), downloads the
  ffmpeg 9.1 LGPL win64 build (SHA-256 verified against the GitHub
  release asset digest, version asserted, encoder probe recorded:
  `libopenh264` when present, otherwise the documented `mpeg4`
  fallback), builds `NanaHost.exe` and `nana-host.exe`, and produces
  `NanaHost-Setup.exe`. The installer is German, installs to
  Program Files, creates shortcuts, and its uninstaller leaves
  `C:\nanaimut` and the data directory untouched.

### Android host

- Same Dioxus UI over the mobile renderer. The host core runs
  in-process; a foreground service (`dataSync` type, partial wake
  lock, German notification) keeps the server alive while it runs,
  and the settings screen offers the battery-optimization exemption
  request with its current state.
- Videos live in the app-specific external directory
  (`Android/data/com.nanaimut.host/files/nanaimut`). Adding a video
  uses the system document picker (SAF): the picked file is copied
  into the app cache with a persistable grant, thumbnailed through
  `MediaMetadataRetriever`, then moved or copied into the video
  folder; move additionally deletes the original through
  `DocumentsContract` when the grant allows it.
- cloudflared ships as `libcloudflared.so` in `jniLibs/arm64-v8a`,
  cross-compiled in CI from the official source at tag 2026.12.2
  (`GOOS=android GOARCH=arm64`); the app extracts it with the native
  libraries and executes it from the native library directory.
- Android has no bundled ffmpeg in this milestone: compatible
  H.264/AAC MP4 files stream as originals, thumbnails in the host UI
  come from `MediaMetadataRetriever`, and transcoding plus
  client-side library thumbnails need the Windows host (or a future
  Android ffmpeg bundle). The host reports this honestly through
  the existing manifest transcode states.

### M5 Workstream B provisional choices and unproven areas

- Dioxus pin: the CLI is 0.7.12 (`dx 0.7.12` in CI) while the
  published `dioxus` crates top out at 0.7.10 on the 0.7 line, so
  the apps pin `dioxus =0.7.10`. There is no `dioxus 0.7.12` crate
  to pin.
- The ffmpeg 9.1 LGPL asset comes from the rolling `latest` release
  of FFmpeg-Builds; CI verifies the asset digest from the GitHub API
  at download time and asserts the 9.1 version string, so the pin is
  the 9.1 branch asset rather than a frozen hash. The encoder probe
  result is recorded in the `ffmpeg-probe.txt` artifact; if the LGPL
  build ever drops `libopenh264`, transcoding falls back to `mpeg4`
  (MPEG-4 Part 2), which phones may not decode — the probe warning
  in CI is the signal to revisit the bundle.
- Real-device behavior remains unproven until the device gate:
  tray and lid behavior on the real laptop, WebView2 rendering,
  Android foreground-service survival under Doze, SAF move semantics
  per file provider, and cloudflared execution from the native
  library directory on the spare Android device.

### M5 completion (v1.0.0)

- Nobar APK `com.nanaimut.bgt` and host APK `com.nanaimut.host`
  (version 1.0.0, versionCode 1) build in CI and are signed locally
  with the release keystore; signed finals and SHA256 sums are kept
  outside the repo with the keystore backup.
- The Windows installer `NanaHost-Setup.exe` is built by the
  `windows-installer` CI job and published on the v1.0.0 release.
- Host update serving expects `nana.apk` and `nana-host.apk` in the
  host update directory (`NANA_UPDATE_DIR`, default
  `<data_dir>/updates`).
- Unproven until the two-device gate: WebView transparency over the
  Media3 surface, YouTube IFrame behavior, PiP and background
  playback on real phones, FCM delivery to a real device, tunnel
  Healthy state, and Windows lid-closed serving on the real laptop.
