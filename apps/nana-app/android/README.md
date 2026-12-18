# Nana Imut Android FCM bridge

Workstream C FCM bridge, integrated by Workstream A into the app
Android project. The host sends FCM data-only messages; no chat,
invite, or presence content ever travels through FCM. The phone wakes,
syncs its encrypted MLS inbox from the host, decrypts locally, and
only then builds a local notification from decrypted state.

## Push payload contract (host to phone)

FCM HTTP v1, project `nana-imut-37a2b`, targeted with `message.fid`.
The message contains exactly:

```json
{
  "message": {
    "fid": "<firebase installation id>",
    "data": { "type": "mls", "v": "1" },
    "android": { "priority": "HIGH" }
  }
}
```

`data.type` is `mls` when an encrypted MLS message was queued for an
offline partner, or `presence` when the partner came online while this
phone was offline. Chat versus watch-invite is decided on the phone
after decryption (the `SyncEnvelope` body), because the host cannot
read MLS payloads and must not learn which kind of message it relayed.

## Files

All Kotlin sources live in `src/main/java/com/nanaimut/bgt/`:

- `NanaMessagingService.kt` — receives data messages, enqueues the
  sync worker, refreshes the FID on token rotation.
- `NanaFcm.kt` — FID fetch and delivery to Rust, push toggle handling,
  wake handling.
- `NanaSyncWorker.kt` — expedited WorkManager worker that runs the
  headless Rust inbox sync.
- `NanaNotifications.kt` — channels and local notification builders
  (chat, invite, presence, now playing).
- `NanaNative.kt` — JNI declarations matching `src/bridge.rs`,
  including `nativeSyncInbox`.
- `NanaFirebase.kt` — initializes Firebase from the bundled
  `assets/google-services.json` (no google-services Gradle plugin;
  the Dioxus-generated project does not run it).
- `NanaInitProvider.kt` — content provider that initializes Firebase
  and notification channels at process start, including FCM wake-ups
  that start the process without an Activity.
- `NanaBridge.kt` — Rust-to-Kotlin statics (player, notifications,
  push toggle, share, toast).
- `NanaPlaybackService.kt` — Media3 session service for local
  playback; the now-playing notification is local and never uses FCM.

`src/main/AndroidManifest.xml` declares the messaging service, the
default notification channel and icon, and the permissions (INTERNET,
POST_NOTIFICATIONS, WAKE_LOCK, FOREGROUND_SERVICE,
FOREGROUND_SERVICE_MEDIA_PLAYBACK, RECORD_AUDIO).
`scripts/android-static-check.sh` asserts the package, version, and
permissions against the built APK.

## Bridge contract

Kotlin to Rust (`src/bridge.rs`):

| JNI function | Behavior |
| --- | --- |
| `NanaNative.nativeFcmToken(fid)` | Emits `BridgeEvent::FcmToken`. The runtime stores the value in `AppConfig.fcm_token` and, when logged in with `AppConfig.push_enabled` true, registers it with `NanaClient::fcm_register`. The registered value is the Firebase installation id (FID), which the host targets with `message.fid`. |
| `NanaNative.nativeSyncInbox(filesDir, pushType): Int` | Headless entry point for the sync worker (no Activity). Loads config and client state from `filesDir`, drains the MLS inbox fully (fetch, decrypt, apply, ack, repeat until empty), posts local notifications through `show_notification` for new chat messages, watch invites, and partner-online transitions, then returns 0 on success, 1 for a transient failure the worker should retry, and 2 for a permanent failure. For `pushType` `presence`, no inbox content is required; post the partner-online notification when presence changed to online. |

Rust to Kotlin (`NanaBridge` statics):

| Static method | Behavior |
| --- | --- |
| `NanaBridge.setPushEnabled(enabled)` | Delegate to `NanaFcm.setPushEnabled(enabled)`. On true, the FID is fetched and delivered through `nativeFcmToken`. On false, the Firebase installation id is deleted; the runtime also calls `NanaClient::fcm_unregister` and clears `AppConfig.fcm_token`. |
| `NanaBridge.showNotification(id, title, body)` | Delegate to `NanaNotifications.showById(context, id, title, body)`. Ids: 1001 chat, 1002 invite, 1003 presence. Titles and bodies come from locally decrypted state only. |
| `NanaBridge.cancelNotification(id)` | Delegate to `NanaNotifications.cancel(context, id)`. |

The worker uses `ExistingWorkPolicy.KEEP`, so `nativeSyncInbox` must
drain until the inbox is empty; a message arriving mid-sync is picked
up by the same drain loop.

The now-playing notification is not part of this bridge: it is a local
MediaSession notification from `NanaPlaybackService` with live
progress. FCM is never used for playback state.

## Gradle wiring

`build.gradle.kts` declares the Firebase BOM, `firebase-messaging`,
`firebase-installations`, WorkManager, and core-ktx. Media3 1.11.1
requires compileSdk 36 and Kotlin metadata 2.2, while dx 0.7.12 pins
AGP 8.7.0 and Kotlin 2.0.20 in the generated root project. The Android
CI workflow therefore sets `android.suppressUnsupportedCompileSdk=36`
and installs a Gradle init script that forces
`kotlin-gradle-plugin` and `kotlin-stdlib` to 2.2.10; replicate both
when bundling outside CI. Firebase is
initialized manually by `NanaFirebase` from
`src/main/assets/google-services.json` (project `nana-imut-37a2b`,
package `com.nanaimut.bgt`), so no `com.google.gms.google-services`
plugin is applied. The canonical copy lives at
`apps/nana-app/google-services.json`; keep the assets copy in sync
with it.

## Runtime wiring

1. After a successful login, when `AppConfig.push_enabled` is true,
   call `bridge::set_push_enabled(true)` so the FID is fetched and
   delivered through `BridgeEvent::FcmToken`; register it with
   `NanaClient::fcm_register`.
2. Push settings toggle: persist `AppConfig.push_enabled`, call
   `bridge::set_push_enabled(enabled)`, and on disable also call
   `NanaClient::fcm_unregister` and clear `AppConfig.fcm_token`.
3. Request the `POST_NOTIFICATIONS` runtime permission from the UI
   before expecting notifications on Android 13 and newer.
