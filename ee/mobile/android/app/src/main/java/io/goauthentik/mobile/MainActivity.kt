package io.goauthentik.mobile

import android.Manifest
import android.app.NotificationManager
import android.content.ClipboardManager
import android.content.Intent
import android.os.Bundle
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.lifecycleScope
import com.google.mlkit.vision.barcode.common.Barcode
import com.google.mlkit.vision.codescanner.GmsBarcodeScannerOptions
import com.google.mlkit.vision.codescanner.GmsBarcodeScanning
import kotlinx.coroutines.launch

class MainActivity : FragmentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 0)
        handle(intent)
        setContent { AuthentikTheme { Main(this) } }
    }

    override fun onResume() {
        super.onResume()
        // Catch requests whose push never arrived.
        lifecycleScope.launch { Model.refresh() }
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
        if (tx != null && device != null) {
            // Action buttons don't dismiss their notification by themselves.
            getSystemService(NotificationManager::class.java).cancel(intent.getIntExtra("notification_id", 0))
            val answer = when (intent.getStringExtra("answer")) {
                "accept" -> true
                "deny" -> false
                else -> null
            }
            Model.open(tx, device, this, answer)
        }
        // A recreated activity would otherwise act on the same notification again.
        intent.removeExtra("tx_id")
    }

    /** Scans the enrollment QR code with Google's code scanner. */
    fun scan() {
        val options = GmsBarcodeScannerOptions.Builder().setBarcodeFormats(Barcode.FORMAT_QR_CODE).build()
        GmsBarcodeScanning.getClient(this, options).startScan()
            .addOnSuccessListener { code -> code.rawValue?.let { Model.addAccount(it, this) } }
            .addOnFailureListener { Model.error = it.message ?: it.toString() }
    }

    /** Enrolls from an `authentik://enroll?...` link copied to the clipboard. */
    fun paste() {
        val text = getSystemService(ClipboardManager::class.java).primaryClip?.getItemAt(0)?.coerceToText(this)?.toString()
        if (text != null) Model.addAccount(text, this) else Model.error = "Copy the enrollment link from authentik first."
    }
}

private enum class Tab(val label: String, val icon: ImageVector) {
    ACCOUNTS("Accounts", Icons.Filled.Lock),
    ACTIVITY("Activity", Icons.Filled.Notifications),
    SETTINGS("Settings", Icons.Filled.Settings)
}

@Composable
private fun Main(activity: MainActivity) {
    var tab by rememberSaveable { mutableStateOf(Tab.ACCOUNTS) }
    var open by rememberSaveable { mutableStateOf<String?>(null) }
    val account = Model.accounts.firstOrNull { it.deviceUuid == open }
    BackHandler(account != null) { open = null }

    Scaffold(
        topBar = {
            BrandTopBar(
                navigationIcon = {
                    if (account != null) {
                        IconButton({ open = null }) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back") }
                    }
                },
                actions = {
                    if (account == null && tab == Tab.ACCOUNTS) {
                        Box {
                            var menu by remember { mutableStateOf(false) }
                            IconButton({ menu = true }) { Icon(Icons.Filled.Add, contentDescription = "Add account") }
                            DropdownMenu(menu, { menu = false }) {
                                DropdownMenuItem({ Text("Scan QR code") }, {
                                    menu = false
                                    activity.scan()
                                })
                                DropdownMenuItem({ Text("Paste link") }, {
                                    menu = false
                                    activity.paste()
                                })
                            }
                        }
                    }
                }
            )
        },
        bottomBar = {
            NavigationBar {
                Tab.entries.forEach {
                    NavigationBarItem(
                        selected = tab == it,
                        onClick = {
                            tab = it
                            open = null
                        },
                        icon = { Icon(it.icon, contentDescription = null) },
                        label = { Text(it.label) }
                    )
                }
            }
        }
    ) { pad ->
        Box(Modifier.padding(pad)) {
            when {
                account != null -> AccountScreen(account) { open = null }
                tab == Tab.ACCOUNTS -> AccountsScreen { open = it.deviceUuid }
                tab == Tab.ACTIVITY -> ActivityScreen()
                tab == Tab.SETTINGS -> SettingsScreen()
            }
        }
    }
    RequestSheets(activity)
    Model.error?.let {
        AlertDialog(
            onDismissRequest = { Model.error = null },
            confirmButton = { TextButton({ Model.error = null }) { Text("OK") } },
            title = { Text("Error") },
            text = { Text(it) }
        )
    }
}
