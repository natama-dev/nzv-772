package com.nanaimut.bgt

import android.Manifest
import android.app.Activity
import android.app.PictureInPictureParams
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.Color
import android.media.MediaPlayer
import android.media.MediaRecorder
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Rational
import android.view.View
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.Toast
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.ui.PlayerView
import java.io.File
import java.lang.ref.WeakReference

object NanaBridge {
    private val mainHandler = Handler(Looper.getMainLooper())
    private var serviceRef: WeakReference<NanaPlaybackService>? = null
    private var playerView: PlayerView? = null
    private var playerViewActivity: WeakReference<Activity>? = null
    private var pendingLoad: PendingLoad? = null
    private var recorder: MediaRecorder? = null
    private var recordFile: File? = null
    private var recordStartedAt: Long = 0L
    private var voicePlayer: MediaPlayer? = null
    private var lastRect: IntArray = intArrayOf(0, 0, 0, 0)
    private var lastVisible: Boolean = false
    private var pipWatcherStarted: Boolean = false

    private data class PendingLoad(
        val url: String,
        val title: String,
        val positionMs: Long,
        val play: Boolean
    )

    fun attach(activity: Activity) {
        mainHandler.post {
            startPipWatcher(activity)
            val exoPlayer = serviceRef?.get()?.playerInstance()
            if (exoPlayer != null) {
                ensurePlayerView(activity, exoPlayer)
                applyRect()
            }
        }
    }

    fun detach(activity: Activity) {
        mainHandler.post {
            if (playerViewActivity?.get() === activity) {
                playerView?.player = null
                playerView = null
                playerViewActivity = null
            }
        }
    }

    fun bindService(service: NanaPlaybackService, exoPlayer: ExoPlayer) {
        serviceRef = WeakReference(service)
        mainHandler.post {
            val activity = NanaAppState.activity()
            if (activity != null) {
                ensurePlayerView(activity, exoPlayer)
                applyRect()
            }
            val pending = pendingLoad
            if (pending != null) {
                pendingLoad = null
                service.load(pending.url, pending.title, pending.positionMs, pending.play)
            }
        }
    }

    fun unbindService(service: NanaPlaybackService) {
        if (serviceRef?.get() === service) {
            serviceRef = null
        }
        mainHandler.post {
            playerView?.player = null
        }
    }

    private fun findWebView(view: View): android.webkit.WebView? {
        if (view is android.webkit.WebView) {
            return view
        }
        if (view is android.view.ViewGroup) {
            for (index in 0 until view.childCount) {
                val found = findWebView(view.getChildAt(index))
                if (found != null) {
                    return found
                }
            }
        }
        return null
    }

    private fun ensurePlayerView(activity: Activity, exoPlayer: ExoPlayer) {
        val current = playerView
        if (current != null && playerViewActivity?.get() === activity) {
            if (current.player !== exoPlayer) {
                current.player = exoPlayer
            }
            return
        }
        val decor = activity.window.decorView as FrameLayout
        decor.setBackgroundColor(Color.BLACK)
        activity.window.setBackgroundDrawableResource(android.R.color.black)
        val webView = findWebView(decor)
        webView?.setBackgroundColor(Color.TRANSPARENT)
        val view = PlayerView(activity)
        view.player = exoPlayer
        view.useController = false
        view.setBackgroundColor(Color.BLACK)
        val params = FrameLayout.LayoutParams(0, 0)
        decor.addView(view, 0, params)
        playerView = view
        playerViewActivity = WeakReference(activity)
    }

    private fun applyRect() {
        val view = playerView ?: return
        val activity = playerViewActivity?.get() ?: return
        val params = view.layoutParams as? FrameLayout.LayoutParams ?: return
        val decor = activity.window.decorView
        val webView = findWebView(decor)
        var offsetX = 0
        var offsetY = 0
        if (webView != null) {
            val webLocation = IntArray(2)
            val decorLocation = IntArray(2)
            webView.getLocationOnScreen(webLocation)
            decor.getLocationOnScreen(decorLocation)
            offsetX = webLocation[0] - decorLocation[0]
            offsetY = webLocation[1] - decorLocation[1]
        }
        params.leftMargin = lastRect[0] + offsetX
        params.topMargin = lastRect[1] + offsetY
        params.width = lastRect[2]
        params.height = lastRect[3]
        view.layoutParams = params
        view.visibility = if (lastVisible && lastRect[2] > 0 && lastRect[3] > 0) View.VISIBLE else View.GONE
    }

    private fun startPipWatcher(activity: Activity) {
        if (pipWatcherStarted) {
            return
        }
        pipWatcherStarted = true
        var wasInPip = false
        val runnable = object : Runnable {
            override fun run() {
                val current = NanaAppState.activity()
                val inPip = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
                    current?.isInPictureInPictureMode == true
                } else {
                    false
                }
                if (inPip != wasInPip) {
                    wasInPip = inPip
                    runCatching { NanaNative.nativePipChanged(inPip) }
                }
                mainHandler.postDelayed(this, 500L)
            }
        }
        mainHandler.post(runnable)
    }

    @JvmStatic
    fun playerLoad(url: String, title: String, positionMs: Long, play: Boolean) {
        mainHandler.post {
            val activity = NanaAppState.activity()
            val service = serviceRef?.get()
            if (service != null) {
                service.load(url, title, positionMs, play)
            } else {
                pendingLoad = PendingLoad(url, title, positionMs, play)
                if (activity != null) {
                    val intent = Intent(activity, NanaPlaybackService::class.java)
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                        activity.startForegroundService(intent)
                    } else {
                        activity.startService(intent)
                    }
                }
            }
        }
    }

    @JvmStatic
    fun playerPlay() {
        mainHandler.post { serviceRef?.get()?.play() }
    }

    @JvmStatic
    fun playerPause() {
        mainHandler.post { serviceRef?.get()?.pause() }
    }

    @JvmStatic
    fun playerSeek(positionMs: Long) {
        mainHandler.post { serviceRef?.get()?.seek(positionMs) }
    }

    @JvmStatic
    fun playerSetRate(rateMilli: Int) {
        mainHandler.post { serviceRef?.get()?.setRate(rateMilli) }
    }

    @JvmStatic
    fun playerSetVolume(volume: Float) {
        mainHandler.post { serviceRef?.get()?.setVolume(volume) }
    }

    @JvmStatic
    fun playerStop() {
        mainHandler.post {
            serviceRef?.get()?.stopPlayback()
        }
    }

    @JvmStatic
    fun playerSetRect(x: Int, y: Int, width: Int, height: Int, visible: Boolean) {
        mainHandler.post {
            lastRect = intArrayOf(x, y, width, height)
            lastVisible = visible
            val activity = NanaAppState.activity()
            val exoPlayer = serviceRef?.get()?.playerInstance()
            if (activity != null && exoPlayer != null) {
                ensurePlayerView(activity, exoPlayer)
            }
            applyRect()
        }
    }

    @JvmStatic
    fun setFullscreen(fullscreen: Boolean) {
        mainHandler.post {
            val activity = NanaAppState.activity() ?: return@post
            val window = activity.window
            if (fullscreen) {
                window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                activity.requestedOrientation = android.content.pm.ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    window.insetsController?.hide(android.view.WindowInsets.Type.systemBars())
                    window.insetsController?.systemBarsBehavior =
                        android.view.WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                } else {
                    @Suppress("DEPRECATION")
                    window.decorView.systemUiVisibility =
                        View.SYSTEM_UI_FLAG_FULLSCREEN or View.SYSTEM_UI_FLAG_HIDE_NAVIGATION or View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                }
            } else {
                window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                activity.requestedOrientation = android.content.pm.ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    window.insetsController?.show(android.view.WindowInsets.Type.systemBars())
                } else {
                    @Suppress("DEPRECATION")
                    window.decorView.systemUiVisibility = View.SYSTEM_UI_FLAG_VISIBLE
                }
            }
        }
    }

    @JvmStatic
    fun setKeepScreenOn(enabled: Boolean) {
        mainHandler.post {
            val activity = NanaAppState.activity() ?: return@post
            if (enabled) {
                activity.window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            } else {
                activity.window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            }
        }
    }

    @JvmStatic
    fun enterPip() {
        mainHandler.post {
            val activity = NanaAppState.activity() ?: return@post
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                val params = PictureInPictureParams.Builder()
                    .setAspectRatio(Rational(16, 9))
                    .build()
                runCatching { activity.enterPictureInPictureMode(params) }
            }
        }
    }

    @JvmStatic
    fun setBrightness(value: Float) {
        mainHandler.post {
            val activity = NanaAppState.activity() ?: return@post
            val params = activity.window.attributes
            params.screenBrightness = if (value < 0f) {
                WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE
            } else {
                value.coerceIn(0.01f, 1f)
            }
            activity.window.attributes = params
        }
    }

    @JvmStatic
    fun startRecording() {
        mainHandler.post {
            val activity = NanaAppState.activity() ?: return@post
            if (ContextCompat.checkSelfPermission(activity, Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
                ActivityCompat.requestPermissions(activity, arrayOf(Manifest.permission.RECORD_AUDIO), 41)
                runCatching { NanaNative.nativeRecorderEvent(false, 0L, ByteArray(0)) }
                return@post
            }
            stopRecordingInternal(sendEvent = false)
            val file = File(activity.cacheDir, "voice-note.m4a")
            val mediaRecorder = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                MediaRecorder(activity)
            } else {
                @Suppress("DEPRECATION")
                MediaRecorder()
            }
            runCatching {
                mediaRecorder.setAudioSource(MediaRecorder.AudioSource.MIC)
                mediaRecorder.setOutputFormat(MediaRecorder.OutputFormat.MPEG_4)
                mediaRecorder.setAudioEncoder(MediaRecorder.AudioEncoder.AAC)
                mediaRecorder.setAudioSamplingRate(44100)
                mediaRecorder.setAudioEncodingBitRate(64000)
                mediaRecorder.setOutputFile(file.absolutePath)
                mediaRecorder.prepare()
                mediaRecorder.start()
                recorder = mediaRecorder
                recordFile = file
                recordStartedAt = System.currentTimeMillis()
            }.onFailure {
                runCatching { mediaRecorder.release() }
                runCatching { NanaNative.nativeRecorderEvent(false, 0L, ByteArray(0)) }
            }
        }
    }

    @JvmStatic
    fun stopRecording() {
        mainHandler.post { stopRecordingInternal(sendEvent = true) }
    }

    private fun stopRecordingInternal(sendEvent: Boolean) {
        val mediaRecorder = recorder ?: return
        recorder = null
        val duration = (System.currentTimeMillis() - recordStartedAt).coerceAtLeast(0L)
        val ok = runCatching { mediaRecorder.stop() }.isSuccess
        runCatching { mediaRecorder.release() }
        if (!sendEvent) {
            return
        }
        val file = recordFile
        val bytes = if (ok && file != null && file.exists()) {
            runCatching { file.readBytes() }.getOrDefault(ByteArray(0))
        } else {
            ByteArray(0)
        }
        runCatching { NanaNative.nativeRecorderEvent(bytes.isNotEmpty(), duration, bytes) }
    }

    @JvmStatic
    fun playVoice(bytes: ByteArray) {
        mainHandler.post {
            val activity = NanaAppState.activity() ?: return@post
            stopVoiceInternal()
            val file = File(activity.cacheDir, "voice-play.m4a")
            runCatching {
                file.writeBytes(bytes)
                val player = MediaPlayer()
                player.setDataSource(file.absolutePath)
                player.setOnCompletionListener { stopVoiceInternal() }
                player.prepare()
                player.start()
                voicePlayer = player
            }
        }
    }

    @JvmStatic
    fun stopVoice() {
        mainHandler.post { stopVoiceInternal() }
    }

    private fun stopVoiceInternal() {
        val player = voicePlayer ?: return
        voicePlayer = null
        runCatching { player.stop() }
        runCatching { player.release() }
    }

    @JvmStatic
    fun pickPhoto() {
        mainHandler.post {
            val activity = NanaAppState.activity() ?: return@post
            val intent = Intent(activity, NanaPhotoActivity::class.java)
            runCatching { activity.startActivity(intent) }
        }
    }

    @JvmStatic
    fun showNotification(id: Int, title: String, body: String) {
        val activity = NanaAppState.activity()
        val context = activity?.applicationContext ?: return
        NanaNotifications.showById(context, id, title, body)
    }

    @JvmStatic
    fun cancelNotification(id: Int) {
        val activity = NanaAppState.activity()
        val context = activity?.applicationContext ?: return
        NanaNotifications.cancel(context, id)
    }

    @JvmStatic
    fun setPushEnabled(enabled: Boolean) {
        NanaFcm.setPushEnabled(enabled)
    }

    @JvmStatic
    fun requestNotificationPermission() {
        mainHandler.post {
            val activity = NanaAppState.activity() ?: return@post
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                if (ContextCompat.checkSelfPermission(activity, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
                    ActivityCompat.requestPermissions(activity, arrayOf(Manifest.permission.POST_NOTIFICATIONS), 43)
                }
            }
        }
    }

    @JvmStatic
    fun shareText(title: String, text: String) {
        mainHandler.post {
            val activity = NanaAppState.activity() ?: return@post
            val intent = Intent(Intent.ACTION_SEND).apply {
                type = "text/plain"
                putExtra(Intent.EXTRA_SUBJECT, title)
                putExtra(Intent.EXTRA_TEXT, text)
            }
            runCatching { activity.startActivity(Intent.createChooser(intent, title)) }
        }
    }

    @JvmStatic
    fun toast(message: String) {
        mainHandler.post {
            val activity = NanaAppState.activity() ?: return@post
            Toast.makeText(activity, message, Toast.LENGTH_SHORT).show()
        }
    }

    @JvmStatic
    fun isLandscape(): Boolean {
        val activity = NanaAppState.activity() ?: return false
        return activity.resources.configuration.orientation == Configuration.ORIENTATION_LANDSCAPE
    }
}
