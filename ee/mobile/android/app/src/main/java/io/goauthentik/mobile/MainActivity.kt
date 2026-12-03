package io.goauthentik.mobile

import android.Manifest
import android.content.Intent
import android.os.Bundle
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.OutlinedTextField
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.fragment.app.FragmentActivity
import uniffi.ak_mobile_core.Decision

class MainActivity : FragmentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 0)
        handle(intent)
        setContent { MaterialTheme { Main(this) } }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handle(intent)
    }

    private fun handle(intent: Intent) {
        val data = intent.data
        if (data?.scheme == "authentik") Model.addAccount(data.toString(), this)
        val tx = intent.getStringExtra("tx_id")
        val device = intent.getStringExtra("device_uuid")
        if (tx != null && device != null) Model.open(tx, device)
    }
}

@Composable
private fun Main(activity: FragmentActivity) {
    Scaffold { pad ->
        Column(Modifier.padding(pad).fillMaxSize()) {
            val pending = Model.pending
            if (pending != null) {
                ChallengeScreen(activity, pending)
            } else if (Model.accounts.isEmpty()) {
                Text("Scan the enrollment QR code from authentik with your camera.", Modifier.padding(16.dp))
            } else {
                LazyColumn {
                    items(Model.accounts) {
                        ListItem(headlineContent = { Text(android.net.Uri.parse(it.instanceUrl).host ?: it.instanceUrl) }, supportingContent = { Text(it.deviceUuid) })
                    }
                }
            }
        }
        Model.error?.let {
            AlertDialog(
                onDismissRequest = { Model.error = null },
                confirmButton = { TextButton({ Model.error = null }) { Text("OK") } },
                text = { Text(it) },
            )
        }
    }
}

@Composable
private fun ChallengeScreen(activity: FragmentActivity, p: Pending) {
    val c = p.challenge
    Column(Modifier.padding(16.dp).fillMaxSize(), verticalArrangement = Arrangement.spacedBy(12.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Text(c.title, style = MaterialTheme.typography.headlineSmall)
        Text(c.body)
        c.clientIp?.let { Text(it) }
        c.extra.toSortedMap().forEach { (k, v) -> Text("$k: $v") }
        if (c.numberInput) {
            var typed by remember { mutableStateOf("") }
            OutlinedTextField(typed, { typed = it.filter(Char::isDigit).take(2) }, label = { Text("Number shown on your login screen") },
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.NumberPassword))
            Button({ Model.decide(activity, p, Decision.ACCEPT, typed.toUIntOrNull()) }, enabled = typed.toUIntOrNull() != null) { Text("Continue") }
        } else if (c.numberChoices.isEmpty()) {
            Button({ Model.decide(activity, p, Decision.ACCEPT) }) { Text("Approve") }
        } else {
            Text("Tap the number shown on your login screen")
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                c.numberChoices.forEach { n ->
                    Button({ Model.decide(activity, p, Decision.ACCEPT, n) }) { Text("$n", style = MaterialTheme.typography.headlineMedium) }
                }
            }
        }
        OutlinedButton({ Model.decide(activity, p, Decision.DENY) }) { Text("Deny") }
        OutlinedButton({ Model.decide(activity, p, Decision.REPORT) }) { Text("This wasn't me") }
    }
}
