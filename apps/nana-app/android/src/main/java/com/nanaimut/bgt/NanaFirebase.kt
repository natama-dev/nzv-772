package com.nanaimut.bgt

import android.content.Context
import com.google.firebase.FirebaseApp
import com.google.firebase.FirebaseOptions
import org.json.JSONObject

object NanaFirebase {
    fun init(context: Context) {
        if (FirebaseApp.getApps(context).isNotEmpty()) {
            return
        }
        val options = runCatching { optionsFromAsset(context) }.getOrNull() ?: return
        runCatching { FirebaseApp.initializeApp(context, options) }
    }

    private fun optionsFromAsset(context: Context): FirebaseOptions {
        val text = context.assets.open("google-services.json").bufferedReader().use { it.readText() }
        val root = JSONObject(text)
        val project = root.getJSONObject("project_info")
        val client = root.getJSONArray("client").getJSONObject(0)
        val clientInfo = client.getJSONObject("client_info")
        val apiKey = client.getJSONArray("api_key").getJSONObject(0).getString("current_key")
        return FirebaseOptions.Builder()
            .setApplicationId(clientInfo.getString("mobilesdk_app_id"))
            .setApiKey(apiKey)
            .setProjectId(project.getString("project_id"))
            .setGcmSenderId(project.getString("project_number"))
            .setStorageBucket(project.optString("storage_bucket"))
            .build()
    }
}
