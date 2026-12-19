package com.nanaimut.bgt

import android.app.Activity

object NanaNative {
    init {
        try {
            System.loadLibrary("main")
        } catch (ignored: UnsatisfiedLinkError) {
            try {
                System.loadLibrary("nana_app")
            } catch (ignoredAgain: UnsatisfiedLinkError) {
            }
        }
    }

    external fun nativeInit(activity: Activity, filesDir: String)

    external fun nativePlayerEvent(
        kind: Int,
        positionMs: Long,
        durationMs: Long,
        playing: Boolean,
        buffering: Boolean,
        rateMilli: Int,
        errorCode: Int
    )

    external fun nativeRecorderEvent(ok: Boolean, durationMs: Long, bytes: ByteArray)

    external fun nativePhotoEvent(bytes: ByteArray)

    external fun nativeFcmToken(token: String)

    external fun nativePipChanged(inPip: Boolean)

    external fun nativeLifecycle(foreground: Boolean)

    external fun nativeNotificationAction(action: String)

    external fun nativeSyncInbox(filesDir: String, pushType: String): Int
}
