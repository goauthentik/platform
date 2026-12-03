package io.goauthentik.mobile

import android.app.Application
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Context
import com.google.firebase.FirebaseApp
import com.google.firebase.messaging.FirebaseMessaging
import io.sentry.android.core.SentryAndroid

class App : Application() {
    companion object {
        init {
            // JNA loads the core for uniffi; JNI needs it loaded through the system loader as well.
            System.loadLibrary("ak_mobile_core")
        }

        /** See `Java_io_goauthentik_mobile_App_initTls` in the Rust core. */
        @JvmStatic
        private external fun initTls(context: Context)
    }

    override fun onCreate() {
        super.onCreate()
        SentryAndroid.init(this) {
            // Same project as the rest of authentik-platform (ak-meta, ee/psso, browser-ext).
            it.dsn = "https://c83cdbb55c9bd568ecfa275932b6de17@o4504163616882688.ingest.us.sentry.io/4509208005312512"
            it.release = "ak-platform-ee-mobile-android@${BuildConfig.VERSION_NAME}"
            it.isSendDefaultPii = false
            if (BuildConfig.DEBUG) it.environment = "development"
        }
        initTls(this)
        Store.init(this)
        Model.app = this
        Model.accounts = Store.accounts()
        Model.reloadActivity()
        getSystemService(NotificationManager::class.java).createNotificationChannels(
            listOf(
                NotificationChannel(PushService.CHANNEL, "Sign-in requests", NotificationManager.IMPORTANCE_HIGH),
                NotificationChannel(PushService.EVENTS, "Notifications", NotificationManager.IMPORTANCE_DEFAULT)
            )
        )
        // Firebase is only configured when google-services.json was present at build time.
        if (FirebaseApp.getApps(this).isNotEmpty()) {
            // ponytail: FCM deprecated tokens for installation IDs (register()/onRegistered), but the relay
            // still sends to tokens. Switch once it sends to firebase_installation_id.
            @Suppress("DEPRECATION")
            FirebaseMessaging.getInstance().token.addOnSuccessListener { Model.pushTokenChanged(it) }
        }
    }
}
