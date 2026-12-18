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

`pairing-window` prints a fresh 6-digit pairing code (valid 5 minutes). `reset-password` prints a one-time password reset code for the named account.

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
- MLS state currently lives in the provider's in-memory storage. Persisting group state across app restarts (a durable storage provider) is required before the phone UI ships and is tracked for the sync milestone.
