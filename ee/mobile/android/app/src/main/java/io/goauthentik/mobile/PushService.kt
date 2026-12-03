package io.goauthentik.mobile

import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import uniffi.ak_mobile_core.MobileException
import uniffi.ak_mobile_core.PushKind
import uniffi.ak_mobile_core.openPush

/** Decrypts the push (`enc`/`ct`) with each enrolled account's key and posts a notification. */
class PushService : FirebaseMessagingService() {
    companion object {
        const val CHANNEL = "mfa"
    }

    override fun onNewToken(token: String) = Model.pushTokenChanged(token)

    override fun onMessageReceived(message: RemoteMessage) {
        val enc = message.data["enc"] ?: return
        val ct = message.data["ct"] ?: return
        for (account in Store.accounts()) {
            val key = Store.encryptionKey(account.deviceUuid) ?: continue
            val push = try {
                openPush(key, enc, ct)
            } catch (_: MobileException) {
                continue
            }
            val intent = Intent(this, MainActivity::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
            if (push.kind == PushKind.MFA) {
                intent.putExtra("tx_id", push.txId).putExtra("device_uuid", account.deviceUuid)
            } else {
                Store.addActivity(ActivityItem(account.deviceUuid, ActivityKind.NOTIFICATION, push.title, push.body))
            }
            val id = push.txId.hashCode()
            val notification = Notification.Builder(this, CHANNEL)
                .setSmallIcon(R.drawable.ic_notification)
                .setColor(getColor(R.color.brand))
                .setContentTitle(push.title)
                .setContentText(push.body)
                .setContentIntent(PendingIntent.getActivity(this, id, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT))
                .setAutoCancel(true)
                .build()
            getSystemService(NotificationManager::class.java).notify(id, notification)
            return
        }
    }
}
