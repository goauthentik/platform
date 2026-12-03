package io.goauthentik.mobile

import android.app.Notification
import android.app.NotificationManager
import android.content.Intent
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import java.text.DateFormat
import java.util.Date

@Composable
fun SettingsScreen() {
    val ctx = LocalContext.current
    val notifications = ctx.getSystemService(NotificationManager::class.java)
    // Bumped to re-read the log and notification state.
    var version by remember { mutableIntStateOf(0) }
    val log = remember(version) { Store.log() }
    val enabled = remember(version) { notifications.areNotificationsEnabled() }
    val importance = remember(version) { notifications.getNotificationChannel(PushService.CHANNEL)?.importance }
    LaunchedEffect(Unit) { version++ }

    LazyColumn {
        item { ListTitle("Settings") }
        item { ListItem(trailingContent = { Text(BuildConfig.VERSION_NAME) }) { Text("Version") } }
        item { SectionHeader("Notifications") }
        item { ListItem(trailingContent = { Text(if (enabled) "Allowed" else "Blocked") }) { Text("Permission") } }
        item {
            ListItem(trailingContent = { Text(if (importance == NotificationManager.IMPORTANCE_HIGH) "Pop up" else "Silent") }) {
                Text("Sign-in requests")
            }
        }
        item { ListItem(trailingContent = { Text(if (Model.pushToken.isEmpty()) "Missing" else "Registered") }) { Text("Push token") } }
        item {
            Row(Modifier.padding(horizontal = 8.dp)) {
                TextButton({
                    // Delayed so the phone can be locked first.
                    Handler(Looper.getMainLooper()).postDelayed({
                        notifications.notify(
                            1,
                            Notification.Builder(ctx, PushService.CHANNEL)
                                .setSmallIcon(R.drawable.ic_notification)
                                .setColor(ctx.getColor(R.color.brand))
                                .setContentTitle("Test notification")
                                .setContentText("Notifications from authentik work on this phone.")
                                .build()
                        )
                        Store.log("Test notification shown")
                        version++
                    }, 5000)
                }) { Text("Send test notification") }
                TextButton({
                    ctx.startActivity(
                        Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, ctx.packageName)
                    )
                }) { Text("Open settings") }
            }
            Text(
                "The test arrives after 5 seconds, so you can lock your phone first. It's local, so it checks permissions and alert style, not delivery through the push gateway.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 16.dp)
            )
        }
        item { SectionHeader("Diagnostics") }
        if (log.isEmpty()) {
            item { ListItem { Text("Nothing logged yet.") } }
        }
        items(log) { (date, message) ->
            ListItem(supportingContent = { Text(DateFormat.getDateTimeInstance().format(Date(date))) }) {
                SelectionContainer { Text(message, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall) }
            }
        }
        if (log.isNotEmpty()) {
            item {
                Row(Modifier.padding(horizontal = 8.dp)) {
                    TextButton({
                        val text = log.joinToString("\n") { (d, m) -> "${Date(d)} $m" }
                        ctx.startActivity(
                            Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text), null)
                        )
                    }) { Text("Share log") }
                    TextButton({
                        Store.clearLog()
                        version++
                    }) { Text("Clear log", color = MaterialTheme.colorScheme.error) }
                }
            }
        }
    }
}
