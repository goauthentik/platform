package io.goauthentik.mobile

import android.app.Application
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Context
import com.google.firebase.FirebaseApp
import com.google.firebase.messaging.FirebaseMessaging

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
        initTls(this)
        Store.init(this)
        Model.accounts = Store.accounts()
        getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(PushService.CHANNEL, "Sign-in requests", NotificationManager.IMPORTANCE_HIGH),
        )
        // Firebase is only configured when google-services.json was present at build time.
        if (FirebaseApp.getApps(this).isNotEmpty()) {
            FirebaseMessaging.getInstance().token.addOnSuccessListener { Model.pushTokenChanged(it) }
        }
    }
}
