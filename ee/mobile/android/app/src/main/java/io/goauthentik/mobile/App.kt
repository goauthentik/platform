package io.goauthentik.mobile

import android.app.Application
import android.app.NotificationChannel
import android.app.NotificationManager
import com.google.firebase.FirebaseApp
import com.google.firebase.messaging.FirebaseMessaging

class App : Application() {
    override fun onCreate() {
        super.onCreate()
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
