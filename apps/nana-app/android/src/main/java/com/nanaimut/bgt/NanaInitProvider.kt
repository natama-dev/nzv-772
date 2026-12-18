package com.nanaimut.bgt

import android.app.Activity
import android.app.Application
import android.content.ContentProvider
import android.content.ContentValues
import android.database.Cursor
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import java.lang.ref.WeakReference

object NanaAppState {
    @Volatile
    var activityRef: WeakReference<Activity>? = null

    @Volatile
    var initialized: Boolean = false

    fun activity(): Activity? = activityRef?.get()
}

class NanaInitProvider : ContentProvider() {
    override fun onCreate(): Boolean {
        val appContext = context?.applicationContext ?: return false
        NanaFirebase.init(appContext)
        NanaNotifications.ensureChannels(appContext)
        val application = appContext as? Application ?: return true
        application.registerActivityLifecycleCallbacks(object : Application.ActivityLifecycleCallbacks {
            override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) {
                NanaAppState.activityRef = WeakReference(activity)
                NanaBridge.attach(activity)
                if (!NanaAppState.initialized) {
                    NanaAppState.initialized = true
                    runCatching {
                        NanaNative.nativeInit(activity, activity.filesDir.absolutePath)
                    }
                }
            }

            override fun onActivityStarted(activity: Activity) {
                NanaAppState.activityRef = WeakReference(activity)
            }

            override fun onActivityResumed(activity: Activity) {
                NanaAppState.activityRef = WeakReference(activity)
                NanaBridge.attach(activity)
                runCatching { NanaNative.nativeLifecycle(true) }
            }

            override fun onActivityPaused(activity: Activity) {
                runCatching { NanaNative.nativeLifecycle(false) }
            }

            override fun onActivityStopped(activity: Activity) = Unit

            override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) = Unit

            override fun onActivityDestroyed(activity: Activity) {
                if (NanaAppState.activity() === activity) {
                    NanaAppState.activityRef = null
                }
                NanaBridge.detach(activity)
            }
        })
        Handler(Looper.getMainLooper()).post {
            runCatching { NanaFcm.onFidMayHaveChanged() }
        }
        return true
    }

    override fun query(
        uri: Uri,
        projection: Array<out String>?,
        selection: String?,
        selectionArgs: Array<out String>?,
        sortOrder: String?
    ): Cursor? = null

    override fun getType(uri: Uri): String? = null

    override fun insert(uri: Uri, values: ContentValues?): Uri? = null

    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?): Int = 0

    override fun update(
        uri: Uri,
        values: ContentValues?,
        selection: String?,
        selectionArgs: Array<out String>?
    ): Int = 0
}
