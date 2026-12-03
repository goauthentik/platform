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
        val enc = message.data["enc"]
        val ct = message.data["ct"]
        if (enc == null || ct == null) {
            Store.log("Push without enc/ct: ${message.data.keys}")
            return
        }
        val accounts = Store.accounts()
        val errors = mutableListOf<String>()
        for (account in accounts) {
            val key = Store.encryptionKey(account.deviceUuid)
            if (key == null) {
                errors += "no key for ${account.deviceUuid.take(8)}"
                continue
            }
            val push = try {
                openPush(key, enc, ct)
            } catch (e: MobileException) {
                errors += "${account.deviceUuid.take(8)}: ${e.message}"
                continue
            }
            Store.log("Push decrypted: ${push.kind}, priority ${message.priority}")
            val intent = Intent(this, MainActivity::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
            if (push.kind == PushKind.MFA) {
                intent.putExtra("tx_id", push.txId).putExtra("device_uuid", account.deviceUuid)
            } else {
                Store.addActivity(ActivityItem(account.deviceUuid, ActivityKind.NOTIFICATION, push.title, push.body))
            }
            val id = push.txId.hashCode()
            intent.putExtra("notification_id", id)
            val flags = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
            val builder = Notification.Builder(this, CHANNEL)
                .setSmallIcon(R.drawable.ic_notification)
                .setColor(getColor(R.color.brand))
                .setContentTitle(push.title)
                .setContentText(push.body)
                .setContentIntent(PendingIntent.getActivity(this, id, intent, flags))
                .setAutoCancel(true)
            if (push.kind == PushKind.MFA) {
                // Both answers open the app: signing needs the biometric prompt, which needs an activity.
                fun answer(label: String, value: String) = Notification.Action.Builder(
                    null,
                    label,
                    PendingIntent.getActivity(this, id + value.hashCode(), Intent(intent).putExtra("answer", value), flags)
                ).build()
                builder.addAction(answer("Yes, it's me", "accept"))
                    .addAction(answer("No, it's not me", "deny"))
                    .setCategory(Notification.CATEGORY_STATUS)
                    .setTimeoutAfter(120_000)
            }
            getSystemService(NotificationManager::class.java).notify(id, builder.build())
            return
        }
        Store.log("Push not decrypted: ${accounts.size} accounts; ${errors.joinToString("; ")}")
    }
}
