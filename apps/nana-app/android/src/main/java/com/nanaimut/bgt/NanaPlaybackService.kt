package com.nanaimut.bgt

import android.app.PendingIntent
import android.content.Intent
import android.os.Handler
import android.os.Looper
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.ForwardingPlayer
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaSessionService

class NanaForwardingPlayer(player: Player) : ForwardingPlayer(player) {
    override fun play() {
        runCatching { NanaNative.nativeNotificationAction("play") }
    }

    override fun pause() {
        runCatching { NanaNative.nativeNotificationAction("pause") }
    }

    override fun seekTo(positionMs: Long) {
        runCatching { NanaNative.nativeNotificationAction("seek:$positionMs") }
    }

    override fun seekToNext() {
        runCatching { NanaNative.nativeNotificationAction("next") }
    }

    override fun seekToNextMediaItem() {
        runCatching { NanaNative.nativeNotificationAction("next") }
    }
}

class NanaPlaybackService : MediaSessionService() {
    private var mediaSession: MediaSession? = null
    private var player: ExoPlayer? = null
    private val handler = Handler(Looper.getMainLooper())
    private var ticking = false

    private val tickRunnable = object : Runnable {
        override fun run() {
            reportTick()
            if (ticking) {
                handler.postDelayed(this, 500L)
            }
        }
    }

    override fun onCreate() {
        super.onCreate()
        val exoPlayer = ExoPlayer.Builder(this)
            .setAudioAttributes(
                AudioAttributes.Builder()
                    .setUsage(C.USAGE_MEDIA)
                    .setContentType(C.AUDIO_CONTENT_TYPE_MOVIE)
                    .build(),
                true
            )
            .setHandleAudioBecomingNoisy(true)
            .build()
        player = exoPlayer
        exoPlayer.addListener(object : Player.Listener {
            override fun onPlaybackStateChanged(playbackState: Int) {
                when (playbackState) {
                    Player.STATE_ENDED -> runCatching { NanaNative.nativePlayerEvent(1, 0L, 0L, false, false, 1000, 0) }
                    Player.STATE_BUFFERING -> reportTick()
                    Player.STATE_READY -> reportTick()
                    else -> Unit
                }
            }

            override fun onIsPlayingChanged(isPlaying: Boolean) {
                reportTick()
            }

            override fun onPlayerError(error: PlaybackException) {
                runCatching { NanaNative.nativePlayerEvent(2, 0L, 0L, false, false, 1000, error.errorCode) }
            }
        })
        val sessionActivity = packageManager.getLaunchIntentForPackage(packageName)?.let { intent ->
            intent.flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
            PendingIntent.getActivity(
                this,
                7,
                intent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
            )
        }
        val sessionBuilder = MediaSession.Builder(this, NanaForwardingPlayer(exoPlayer))
        if (sessionActivity != null) {
            sessionBuilder.setSessionActivity(sessionActivity)
        }
        mediaSession = sessionBuilder.build()
        NanaBridge.bindService(this, exoPlayer)
        ticking = true
        handler.post(tickRunnable)
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaSession? {
        return mediaSession
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        val exoPlayer = player
        if (exoPlayer == null || !exoPlayer.playWhenReady || exoPlayer.mediaItemCount == 0) {
            stopSelf()
        }
    }

    override fun onDestroy() {
        ticking = false
        handler.removeCallbacks(tickRunnable)
        NanaBridge.unbindService(this)
        mediaSession?.release()
        mediaSession = null
        player?.release()
        player = null
        super.onDestroy()
    }

    fun load(url: String, title: String, positionMs: Long, play: Boolean) {
        val exoPlayer = player ?: return
        val item = MediaItem.Builder()
            .setUri(url)
            .setMediaMetadata(
                MediaMetadata.Builder()
                    .setTitle(title)
                    .setArtist("Nana Imut")
                    .build()
            )
            .build()
        exoPlayer.setMediaItem(item, positionMs.coerceAtLeast(0L))
        exoPlayer.playWhenReady = play
        exoPlayer.prepare()
        reportTick()
    }

    fun play() {
        player?.play()
        reportTick()
    }

    fun pause() {
        player?.pause()
        reportTick()
    }

    fun seek(positionMs: Long) {
        player?.seekTo(positionMs.coerceAtLeast(0L))
        reportTick()
    }

    fun setRate(rateMilli: Int) {
        val rate = (rateMilli.coerceIn(250, 3000)) / 1000f
        player?.setPlaybackSpeed(rate)
        reportTick()
    }

    fun setVolume(volume: Float) {
        player?.volume = volume.coerceIn(0f, 1f)
    }

    fun stopPlayback() {
        player?.stop()
        player?.clearMediaItems()
        reportTick()
    }

    fun playerInstance(): ExoPlayer? = player

    private fun reportTick() {
        val exoPlayer = player ?: return
        val duration = exoPlayer.duration
        val rateMilli = (exoPlayer.playbackParameters.speed * 1000f).toInt()
        runCatching {
            NanaNative.nativePlayerEvent(
                0,
                exoPlayer.currentPosition.coerceAtLeast(0L),
                if (duration == C.TIME_UNSET) 0L else duration,
                exoPlayer.isPlaying,
                exoPlayer.playbackState == Player.STATE_BUFFERING,
                rateMilli,
                0
            )
        }
    }
}
