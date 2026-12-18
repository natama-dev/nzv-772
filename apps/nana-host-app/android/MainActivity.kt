package dev.dioxus.main

import android.Manifest
import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.graphics.Bitmap
import android.media.MediaMetadataRetriever
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.IBinder
import android.os.PowerManager
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import android.provider.Settings
import java.io.ByteArrayOutputStream
import java.io.File
import java.lang.ref.WeakReference

typealias BuildConfig = com.nanaimut.host.BuildConfig

class MainActivity : WryActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        HostBridge.attach(this)
        if (Build.VERSION.SDK_INT >= 33 &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 41)
        }
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        HostBridge.onActivityResult(requestCode, resultCode, data)
    }
}

object HostBridge {
    private const val REQUEST_PICK = 4201
    private var activityRef: WeakReference<Activity>? = null
    @Volatile private var pendingPath: String? = null
    @Volatile private var pendingUri: Uri? = null

    @JvmStatic
    fun attach(activity: Activity) {
        activityRef = WeakReference(activity)
    }

    private fun activity(): Activity? = activityRef?.get()

    private fun context(): Context? = activity()?.applicationContext

    @JvmStatic
    fun filesDir(): String? = context()?.filesDir?.absolutePath

    @JvmStatic
    fun externalVideoDir(): String? {
        val ctx = context() ?: return null
        val base = ctx.getExternalFilesDir(null) ?: ctx.filesDir
        val dir = File(base, "nanaimut")
        dir.mkdirs()
        return dir.absolutePath
    }

    @JvmStatic
    fun nativeLibDir(): String? = context()?.applicationInfo?.nativeLibraryDir

    @JvmStatic
    fun batteryExemptionOk(): Boolean {
        val ctx = context() ?: return false
        val power = ctx.getSystemService(Context.POWER_SERVICE) as PowerManager
        return power.isIgnoringBatteryOptimizations(ctx.packageName)
    }

    @JvmStatic
    fun requestBatteryExemption() {
        val act = activity() ?: return
        val direct = Intent(
            Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
            Uri.parse("package:" + act.packageName)
        )
        try {
            act.startActivity(direct)
        } catch (error: Exception) {
            try {
                act.startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
            } catch (ignored: Exception) {
            }
        }
    }

    @JvmStatic
    fun startForegroundService() {
        val ctx = context() ?: return
        val intent = Intent(ctx, HostForegroundService::class.java)
        if (Build.VERSION.SDK_INT >= 26) {
            ctx.startForegroundService(intent)
        } else {
            ctx.startService(intent)
        }
    }

    @JvmStatic
    fun stopForegroundService() {
        val ctx = context() ?: return
        ctx.stopService(Intent(ctx, HostForegroundService::class.java))
    }

    @JvmStatic
    fun pickDocument(mime: String) {
        val act = activity() ?: return
        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = mime
            addFlags(
                Intent.FLAG_GRANT_READ_URI_PERMISSION or
                    Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION or
                    Intent.FLAG_GRANT_WRITE_URI_PERMISSION
            )
        }
        act.startActivityForResult(intent, REQUEST_PICK)
    }

    @JvmStatic
    fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (requestCode != REQUEST_PICK || resultCode != Activity.RESULT_OK) {
            return
        }
        val uri = data?.data ?: return
        val act = activity() ?: return
        try {
            val flags = (data.flags and
                (Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION))
            act.contentResolver.takePersistableUriPermission(uri, flags)
        } catch (ignored: Exception) {
        }
        Thread {
            val copied = copyToCache(act, uri)
            if (copied != null) {
                pendingUri = uri
                pendingPath = copied
            }
        }.start()
    }

    private fun copyToCache(act: Activity, uri: Uri): String? {
        return try {
            val name = queryDisplayName(act, uri) ?: "picked-video.mp4"
            val safeName = name.replace(Regex("[^A-Za-z0-9._-]"), "_")
            val dir = File(act.cacheDir, "picked")
            dir.mkdirs()
            val target = File(dir, System.currentTimeMillis().toString() + "-" + safeName)
            act.contentResolver.openInputStream(uri)?.use { input ->
                target.outputStream().use { output -> input.copyTo(output) }
            } ?: return null
            target.absolutePath
        } catch (error: Exception) {
            null
        }
    }

    private fun queryDisplayName(act: Activity, uri: Uri): String? {
        return try {
            act.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
                ?.use { cursor ->
                    if (cursor.moveToFirst()) cursor.getString(0) else null
                }
        } catch (error: Exception) {
            null
        }
    }

    @JvmStatic
    fun takePickedPath(): String? {
        val path = pendingPath
        pendingPath = null
        return path
    }

    @JvmStatic
    fun deletePickedOriginal(): Boolean {
        val uri = pendingUri ?: return false
        val act = activity() ?: return false
        return try {
            val deleted = DocumentsContract.deleteDocument(act.contentResolver, uri)
            if (deleted) {
                pendingUri = null
            }
            deleted
        } catch (error: Exception) {
            false
        }
    }

    @JvmStatic
    fun thumbnailBytes(path: String): ByteArray? {
        val retriever = MediaMetadataRetriever()
        return try {
            retriever.setDataSource(path)
            val durationMs = retriever
                .extractMetadata(MediaMetadataRetriever.METADATA_KEY_DURATION)
                ?.toLongOrNull() ?: 0L
            val frameUs = if (durationMs > 0) durationMs * 100L else 1_000_000L
            val bitmap = retriever.getFrameAtTime(frameUs, MediaMetadataRetriever.OPTION_CLOSEST_SYNC)
                ?: retriever.getFrameAtTime(0L, MediaMetadataRetriever.OPTION_CLOSEST_SYNC)
                ?: return null
            val scaled = scaleToWidth(bitmap, 320)
            val stream = ByteArrayOutputStream()
            scaled.compress(Bitmap.CompressFormat.JPEG, 80, stream)
            stream.toByteArray()
        } catch (error: Exception) {
            null
        } finally {
            try {
                retriever.release()
            } catch (ignored: Exception) {
            }
        }
    }

    private fun scaleToWidth(bitmap: Bitmap, width: Int): Bitmap {
        if (bitmap.width <= width) {
            return bitmap
        }
        val height = (bitmap.height.toFloat() * width.toFloat() / bitmap.width.toFloat()).toInt()
        return Bitmap.createScaledBitmap(bitmap, width, height.coerceAtLeast(1), true)
    }
}

class HostForegroundService : Service() {
    private var wakeLock: PowerManager.WakeLock? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val notification = buildNotification()
        if (Build.VERSION.SDK_INT >= 34) {
            startForeground(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }
        acquireWakeLock()
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        releaseWakeLock()
        super.onDestroy()
    }

    private fun buildNotification(): Notification {
        val manager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        if (Build.VERSION.SDK_INT >= 26) {
            val channel = NotificationChannel(
                CHANNEL_ID,
                "Nana Host",
                NotificationManager.IMPORTANCE_LOW
            )
            manager.createNotificationChannel(channel)
        }
        val openIntent = packageManager.getLaunchIntentForPackage(packageName)
        val pending = PendingIntent.getActivity(
            this,
            0,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
        val builder = if (Build.VERSION.SDK_INT >= 26) {
            Notification.Builder(this, CHANNEL_ID)
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(this)
        }
        return builder
            .setContentTitle("Nana Host läuft")
            .setContentText("Der Server ist aktiv.")
            .setSmallIcon(android.R.drawable.stat_sys_upload)
            .setContentIntent(pending)
            .setOngoing(true)
            .build()
    }

    private fun acquireWakeLock() {
        if (wakeLock?.isHeld == true) {
            return
        }
        val power = getSystemService(Context.POWER_SERVICE) as PowerManager
        wakeLock = power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "nana-host:server").apply {
            setReferenceCounted(false)
            acquire()
        }
    }

    private fun releaseWakeLock() {
        try {
            if (wakeLock?.isHeld == true) {
                wakeLock?.release()
            }
        } catch (ignored: Exception) {
        }
        wakeLock = null
    }

    companion object {
        private const val CHANNEL_ID = "nana-host"
        private const val NOTIFICATION_ID = 4202
    }
}
