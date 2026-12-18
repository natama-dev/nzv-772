package com.nanaimut.bgt

import android.content.Context
import androidx.work.Worker
import androidx.work.WorkerParameters

class NanaSyncWorker(context: Context, params: WorkerParameters) : Worker(context, params) {
    override fun doWork(): Result {
        val pushType = inputData.getString(NanaFcm.KEY_PUSH_TYPE) ?: NanaFcm.DATA_TYPE_MLS
        val filesDir = applicationContext.filesDir.absolutePath
        val outcome = try {
            NanaNative.nativeSyncInbox(filesDir, pushType)
        } catch (error: Throwable) {
            return Result.retry()
        }
        return when (outcome) {
            0 -> Result.success()
            1 -> Result.retry()
            else -> Result.failure()
        }
    }
}
