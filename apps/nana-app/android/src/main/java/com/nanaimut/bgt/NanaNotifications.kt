package com.nanaimut.bgt

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import com.nanaimut.bgt.bridge.R

object NanaNotifications {
    const val CHANNEL_CHAT = "nana_chat"
    const val CHANNEL_INVITE = "nana_invite"
    const val CHANNEL_PRESENCE = "nana_presence"
    const val CHANNEL_NOW_PLAYING = "nana_now_playing"
    const val ID_CHAT = 1001
    const val ID_INVITE = 1002
    const val ID_PRESENCE = 1003
    const val ID_NOW_PLAYING = 1004
    const val KIND_CHAT = "chat"
    const val KIND_INVITE = "invite"
    const val KIND_PRESENCE = "presence"

    fun ensureChannels(context: Context) {
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL_CHAT, "Chat", NotificationManager.IMPORTANCE_HIGH)
        )
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL_INVITE, "Watch invites", NotificationManager.IMPORTANCE_HIGH)
        )
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL_PRESENCE, "Partner online", NotificationManager.IMPORTANCE_DEFAULT)
        )
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL_NOW_PLAYING, "Now playing", NotificationManager.IMPORTANCE_LOW)
        )
    }

    fun show(context: Context, kind: String, title: String, body: String) {
        ensureChannels(context)
        if (!canPost(context)) {
            return
        }
        val channelId: String
        val notificationId: Int
        when (kind) {
            KIND_INVITE -> {
                channelId = CHANNEL_INVITE
                notificationId = ID_INVITE
            }
            KIND_PRESENCE -> {
                channelId = CHANNEL_PRESENCE
                notificationId = ID_PRESENCE
            }
            else -> {
                channelId = CHANNEL_CHAT
                notificationId = ID_CHAT
            }
        }
        val notification = NotificationCompat.Builder(context, channelId)
            .setSmallIcon(R.drawable.ic_stat_nana)
            .setContentTitle(title)
            .setContentText(body)
            .setStyle(NotificationCompat.BigTextStyle().bigText(body))
            .setContentIntent(openAppIntent(context))
            .setAutoCancel(true)
            .build()
        NotificationManagerCompat.from(context).notify(notificationId, notification)
    }

    fun showById(context: Context, notificationId: Int, title: String, body: String) {
        val kind = when (notificationId) {
            ID_INVITE -> KIND_INVITE
            ID_PRESENCE -> KIND_PRESENCE
            else -> KIND_CHAT
        }
        show(context, kind, title, body)
    }

    fun cancel(context: Context, notificationId: Int) {
        NotificationManagerCompat.from(context).cancel(notificationId)
    }

    fun nowPlayingBuilder(context: Context, title: String, body: String): NotificationCompat.Builder {
        ensureChannels(context)
        return NotificationCompat.Builder(context, CHANNEL_NOW_PLAYING)
            .setSmallIcon(R.drawable.ic_stat_nana)
            .setContentTitle(title)
            .setContentText(body)
            .setContentIntent(openAppIntent(context))
            .setOngoing(true)
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
    }

    private fun canPost(context: Context): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
            return true
        }
        return ContextCompat.checkSelfPermission(
            context,
            Manifest.permission.POST_NOTIFICATIONS
        ) == PackageManager.PERMISSION_GRANTED
    }

    private fun openAppIntent(context: Context): PendingIntent {
        val intent = context.packageManager.getLaunchIntentForPackage(context.packageName)
            ?: Intent(context, NanaMessagingService::class.java)
        intent.flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
        return PendingIntent.getActivity(
            context,
            0,
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
    }
}
