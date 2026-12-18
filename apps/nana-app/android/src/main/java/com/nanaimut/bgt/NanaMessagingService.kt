package com.nanaimut.bgt

import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage

class NanaMessagingService : FirebaseMessagingService() {
    override fun onMessageReceived(message: RemoteMessage) {
        val pushType = message.data["type"] ?: NanaFcm.DATA_TYPE_MLS
        NanaFcm.onPushWake(applicationContext, pushType)
    }

    override fun onNewToken(token: String) {
        NanaFcm.onFidMayHaveChanged()
    }
}
