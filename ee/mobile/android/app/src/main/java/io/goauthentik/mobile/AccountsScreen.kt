package io.goauthentik.mobile

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import java.text.DateFormat
import java.util.Date
import kotlinx.coroutines.launch

/** Large title as the first list item, so it scrolls with the content. */
@Composable
fun ListTitle(title: String) {
    Text(
        title,
        style = MaterialTheme.typography.headlineLarge,
        fontWeight = FontWeight.Bold,
        modifier = Modifier.padding(start = 16.dp, top = 16.dp, bottom = 8.dp)
    )
}

@Composable
fun EmptyState(title: String, body: String) {
    Column(
        Modifier.fillMaxSize().padding(32.dp),
        verticalArrangement = Arrangement.Center,
        horizontalAlignment = Alignment.CenterHorizontally
    ) {
        Text(title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
        Text(body, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center)
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AccountsScreen(onOpen: (Account) -> Unit) {
    if (Model.accounts.isEmpty()) {
        Column {
            ListTitle("Accounts")
            ErrorBanner()
            EmptyState("No accounts", "Tap + to scan the enrollment QR code from authentik.")
        }
        return
    }
    val scope = rememberCoroutineScope()
    var refreshing by remember { mutableStateOf(false) }
    // Pull down to look for requests whose push never arrived.
    PullToRefreshBox(refreshing, onRefresh = {
        scope.launch {
            refreshing = true
            Model.refresh()
            refreshing = false
        }
    }) { AccountList(onOpen) }
}

@Composable
private fun AccountList(onOpen: (Account) -> Unit) {
    LazyColumn {
        item { ListTitle("Accounts") }
        item { ErrorBanner() }
        item { ProtectedCard(Model.accounts.size) }
        items(Model.accounts, key = { it.deviceUuid }) { account ->
            ListItem(
                supportingContent = {
                    if (account.removed) {
                        Text("Removed in authentik", color = MaterialTheme.colorScheme.error)
                    } else if (Model.accountErrors.containsKey(account.deviceUuid)) {
                        Text("Couldn't reach the server", color = MaterialTheme.colorScheme.tertiary)
                    } else {
                        Text(listOfNotNull(account.username, account.host).joinToString(" · "))
                    }
                },
                leadingContent = { OrgIcon(account) },
                modifier = Modifier.clickable { onOpen(account) }
            ) { Text(account.name) }
        }
        if (Model.activity.isNotEmpty()) {
            item { SectionHeader("Recent") }
            items(Model.activity.take(3)) { ActivityRow(it) }
        }
    }
}

@Composable
fun SectionHeader(title: String) {
    Text(
        title,
        style = MaterialTheme.typography.titleSmall,
        fontWeight = FontWeight.SemiBold,
        modifier = Modifier.padding(start = 16.dp, top = 24.dp, bottom = 4.dp)
    )
}

@Composable
private fun ProtectedCard(count: Int) {
    Box(
        Modifier.padding(16.dp, 8.dp).fillMaxWidth().clip(RoundedCornerShape(24.dp)).background(Brand)
    ) {
        Image(
            painterResource(R.drawable.icon_white),
            contentDescription = null,
            Modifier.size(150.dp).align(Alignment.TopEnd).offset(34.dp, (-26).dp).alpha(0.22f)
        )
        Row(Modifier.padding(20.dp), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(44.dp).clip(CircleShape).background(Color.White), contentAlignment = Alignment.Center) {
                Icon(Icons.Filled.Lock, contentDescription = null, tint = MaterialTheme.colorScheme.primary)
            }
            Spacer(Modifier.size(14.dp))
            Column {
                val ink = Color(0xFF1A0703)
                Text("You're protected", color = ink, fontWeight = FontWeight.Bold)
                Text("Sign-in requests are on for $count account${if (count == 1) "" else "s"}.", color = ink)
            }
        }
    }
}

@Composable
fun AccountScreen(account: Account, onRemoved: () -> Unit) {
    var confirming by remember { mutableStateOf(false) }
    LazyColumn {
        item {
            Column(Modifier.fillMaxWidth().padding(24.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                OrgIcon(account, 76.dp)
                Spacer(Modifier.height(10.dp))
                Text(account.name, style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.Bold)
                Text(account.host, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        if (account.removed) {
            item {
                Text(
                    "This phone was removed from ${account.name} in authentik. Remove the account here and add it again to keep getting sign-in requests.",
                    color = MaterialTheme.colorScheme.error,
                    modifier = Modifier.padding(horizontal = 24.dp, vertical = 8.dp)
                )
            }
        } else {
            Model.accountErrors[account.deviceUuid]?.let {
                item {
                    Text(
                        it,
                        color = MaterialTheme.colorScheme.tertiary,
                        modifier = Modifier.padding(horizontal = 24.dp, vertical = 8.dp)
                    )
                }
            }
        }
        account.username?.let { item { ListItem(trailingContent = { Text(it) }) { Text("User") } } }
        account.deviceName?.let { item { ListItem(trailingContent = { Text(it) }) { Text("Device name") } } }
        account.added?.let {
            item {
                ListItem(trailingContent = { Text(DateFormat.getDateInstance().format(Date(it))) }) { Text("Added") }
            }
        }
        item {
            TextButton({ confirming = true }, Modifier.padding(8.dp)) {
                Text("Remove from this phone", color = MaterialTheme.colorScheme.error)
            }
            Text(
                "The keys for this account never leave this phone and can't be backed up. On a new phone, add the account again.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 24.dp)
            )
        }
    }
    if (confirming) {
        AlertDialog(
            onDismissRequest = { confirming = false },
            title = { Text("Remove ${account.name}?") },
            text = { Text("You won't get sign-in requests from ${account.name} on this phone anymore.") },
            confirmButton = {
                TextButton({
                    Model.remove(account)
                    onRemoved()
                }) { Text("Remove", color = MaterialTheme.colorScheme.error) }
            },
            dismissButton = { TextButton({ confirming = false }) { Text("Cancel") } }
        )
    }
}

/** [Model.error] as a dismissible card; errors never open dialogs. */
@Composable
private fun ErrorBanner() {
    val error = Model.error ?: return
    Row(
        Modifier
            .padding(16.dp, 8.dp)
            .fillMaxWidth()
            .clip(RoundedCornerShape(16.dp))
            .background(MaterialTheme.colorScheme.errorContainer)
            .padding(start = 16.dp),
        verticalAlignment = Alignment.CenterVertically
    ) {
        Text(error, color = MaterialTheme.colorScheme.onErrorContainer, modifier = Modifier.weight(1f))
        IconButton({ Model.error = null }) {
            Icon(Icons.Filled.Close, contentDescription = "Dismiss", tint = MaterialTheme.colorScheme.onErrorContainer)
        }
    }
}
