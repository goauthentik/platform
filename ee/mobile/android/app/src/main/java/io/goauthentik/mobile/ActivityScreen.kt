package io.goauthentik.mobile

import android.text.format.DateUtils
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.Icon
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import java.text.DateFormat
import java.util.Date

@Composable
fun ActivityScreen() {
    // The push service appends while the app is in the background.
    LaunchedEffect(Unit) { Model.reloadActivity() }
    if (Model.activity.isEmpty()) {
        Column {
            ListTitle("Activity")
            EmptyState("No Activity", "Sign-in requests you answer and notifications from your organisations show up here.")
        }
        return
    }
    val (today, earlier) = Model.activity.partition { DateUtils.isToday(it.date) }
    LazyColumn {
        item { ListTitle("Activity") }
        if (today.isNotEmpty()) {
            item { SectionHeader("Today") }
            items(today) { ActivityRow(it) }
        }
        if (earlier.isNotEmpty()) {
            item { SectionHeader("Earlier") }
            items(earlier) { ActivityRow(it) }
        }
    }
}

@Composable
fun ActivityRow(item: ActivityItem) {
    val account = Model.accounts.firstOrNull { it.deviceUuid == item.deviceUuid }
    val headline = when (item.kind) {
        ActivityKind.APPROVED -> "Signed in to ${item.title}"
        ActivityKind.DENIED -> "Denied sign-in to ${item.title}"
        ActivityKind.REPORTED -> "Reported sign-in to ${item.title}"
        ActivityKind.NOTIFICATION -> item.title
    }
    val badge = when (item.kind) {
        ActivityKind.APPROVED -> Icons.Filled.CheckCircle to Color(0xFF248A3D)
        ActivityKind.DENIED -> Icons.Filled.Close to Color.Gray
        ActivityKind.REPORTED -> Icons.Filled.Warning to Color(0xFFD70015)
        ActivityKind.NOTIFICATION -> null
    }
    ListItem(
        supportingContent = { Text(listOfNotNull(account?.name, item.detail).joinToString(" · "), maxLines = 2) },
        leadingContent = {
            Box {
                OrgIcon(account, 36.dp)
                badge?.let { (icon, color) ->
                    Icon(
                        icon,
                        contentDescription = null,
                        tint = Color.White,
                        modifier = Modifier.align(Alignment.BottomEnd).offset(5.dp, 5.dp).size(18.dp).clip(CircleShape).background(color)
                    )
                }
            }
        },
        trailingContent = {
            Text(
                if (DateUtils.isToday(item.date)) {
                    DateFormat.getTimeInstance(DateFormat.SHORT).format(Date(item.date))
                } else {
                    DateUtils.formatDateTime(null, item.date, DateUtils.FORMAT_SHOW_WEEKDAY or DateUtils.FORMAT_ABBREV_WEEKDAY)
                },
                color = MaterialTheme.colorScheme.onSurfaceVariant
            )
        }
    ) { Text(headline) }
}
