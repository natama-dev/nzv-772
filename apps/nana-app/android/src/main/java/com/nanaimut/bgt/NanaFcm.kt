package com.nanaimut.bgt

import android.content.Context
import androidx.work.ExistingWorkPolicy
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.OutOfQuotaPolicy
import androidx.work.WorkManager
import androidx.work.workDataOf
import com.google.firebase.installations.FirebaseInstallations

object NanaFcm {
    const val DATA_TYPE_MLS = "mls"
    const val DATA_TYPE_PRESENCE = "presence"
    const val DATA_VERSION = "1"
    const val SYNC_WORK_NAME = "nana-sync"
    const val KEY_PUSH_TYPE = "push_type"

    fun fetchFid(onResult: (String?) -> Unit) {
        FirebaseInstallations.getInstance().id
            .addOnCompleteListener { task ->
                onResult(if (task.isSuccessful) task.result else null)
            }
    }

    fun setPushEnabled(enabled: Boolean) {
        if (enabled) {
            fetchFid { fid ->
                if (fid != null) {
                    runCatching { NanaNative.nativeFcmToken(fid) }
                }
            }
        } else {
            FirebaseInstallations.getInstance().delete()
        }
    }

    fun onFidMayHaveChanged() {
        fetchFid { fid ->
            if (fid != null) {
                runCatching { NanaNative.nativeFcmToken(fid) }
            }
        }
    }

    fun onPushWake(context: Context, pushType: String) {
        val request = OneTimeWorkRequestBuilder<NanaSyncWorker>()
            .setExpedited(OutOfQuotaPolicy.RUN_AS_NON_EXPEDITED_WORK_REQUEST)
            .setInputData(workDataOf(KEY_PUSH_TYPE to pushType))
            .build()
        WorkManager.getInstance(context).enqueueUniqueWork(
            SYNC_WORK_NAME,
            ExistingWorkPolicy.KEEP,
            request
        )
    }
}
