package io.goauthentik.mobile

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.LocationOn
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SheetValue
import androidx.compose.material3.Text
import androidx.compose.material3.rememberBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.fragment.app.FragmentActivity
import kotlinx.coroutines.delay
import uniffi.ak_mobile_core.Challenge
import uniffi.ak_mobile_core.Decision

/** Shows [Model.sheet] as a modal bottom sheet. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun RequestSheets(activity: FragmentActivity) {
    val sheet = Model.sheet ?: return
    ModalBottomSheet(
        onDismissRequest = {
            // An unanswered "no" would leave the request pending until it expires.
            if (sheet !is Sheet.Report) Model.sheet = null
        },
        sheetState = rememberBottomSheetState(SheetValue.Hidden, setOf(SheetValue.Hidden, SheetValue.Expanded))
    ) {
        Column(Modifier.verticalScroll(rememberScrollState()).padding(horizontal = 24.dp).padding(bottom = 24.dp)) {
            when (sheet) {
                is Sheet.Request -> RequestContent(activity, sheet.pending)
                is Sheet.Report -> ReportContent(activity, sheet.pending)
                Sheet.Expired -> Result(
                    Icons.Filled.Info,
                    MaterialTheme.colorScheme.onSurfaceVariant,
                    "Request expired",
                    "Start signing in again to get a new request.",
                    "OK"
                )
            }
        }
    }
}

@Composable
private fun ColumnScope.RequestContent(activity: FragmentActivity, pending: Pending) {
    val c = pending.challenge
    val now by produceState(System.currentTimeMillis()) {
        while (true) {
            delay(1000)
            value = System.currentTimeMillis()
        }
    }
    val left = ((pending.expires - now) / 1000).coerceAtLeast(0)
    val total = ((pending.expires - pending.opened) / 1000).coerceAtLeast(1)
    LaunchedEffect(left == 0L) { if (left == 0L) Model.sheet = Sheet.Expired }

    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        Box(
            Modifier.size(104.dp).semantics { contentDescription = "$left seconds left" },
            contentAlignment = Alignment.Center
        ) {
            val track = MaterialTheme.colorScheme.surfaceVariant
            Canvas(Modifier.size(104.dp)) {
                val stroke = 5.dp.toPx()
                val inset = Offset(stroke / 2, stroke / 2)
                val arc = Size(size.width - stroke, size.height - stroke)
                drawArc(track, 0f, 360f, false, inset, arc, style = Stroke(stroke))
                drawArc(Brand, -90f, 360f * left / total, false, inset, arc, style = Stroke(stroke, cap = StrokeCap.Round))
            }
            OrgIcon(pending.account, 72.dp)
        }
        Spacer(Modifier.height(12.dp))
        Text(c.title, style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold, textAlign = TextAlign.Center)
        Text(
            listOfNotNull(pending.account.name, pending.account.username, "%d:%02d left".format(left / 60, left % 60)).joinToString(" · "),
            color = MaterialTheme.colorScheme.onSurfaceVariant
        )
    }
    Spacer(Modifier.height(12.dp))
    Detail(Icons.Filled.LocationOn, "${pending.location}${if (c.geo != null) " · approximate" else ""}")
    (c.extra.filterKeys { it != "Application" }.toSortedMap() + listOfNotNull(c.clientIp?.let { "IP address" to it }))
        .forEach { (k, v) -> ListItem(trailingContent = { Text(v) }) { Text(k) } }
    Spacer(Modifier.height(12.dp))
    Model.sheetError?.let {
        Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
        Spacer(Modifier.height(8.dp))
    }
    Answers(activity, pending, c)
}

@Composable
private fun Detail(icon: ImageVector, text: String) {
    ListItem(leadingContent = { Icon(icon, contentDescription = null) }) { Text(text) }
}

@Composable
private fun ColumnScope.Answers(activity: FragmentActivity, pending: Pending, c: Challenge) {
    val wide = Modifier.fillMaxWidth().heightIn(min = 56.dp)
    when {
        c.numberChoices.isNotEmpty() -> {
            Text("Tap the number shown on your sign-in screen.", color = MaterialTheme.colorScheme.onSurfaceVariant)
            Spacer(Modifier.height(8.dp))
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                c.numberChoices.forEach { n ->
                    FilledTonalButton(
                        { Model.decide(activity, pending, Decision.ACCEPT, n) },
                        Modifier.weight(1f).height(72.dp)
                    ) { Text("$n", fontSize = 30.sp, fontWeight = FontWeight.SemiBold) }
                }
            }
        }
        c.numberInput -> {
            var typed by remember { mutableStateOf("") }
            val focus = remember { FocusRequester() }
            LaunchedEffect(Unit) { focus.requestFocus() }
            Text("Enter the number shown on your sign-in screen.", color = MaterialTheme.colorScheme.onSurfaceVariant)
            Spacer(Modifier.height(8.dp))
            OutlinedTextField(
                typed,
                { value ->
                    // Numbers are always two digits: submit on the second one.
                    typed = value.filter(Char::isDigit).take(2)
                    if (typed.length == 2) Model.decide(activity, pending, Decision.ACCEPT, typed.toUInt())
                },
                Modifier.width(160.dp).align(Alignment.CenterHorizontally).focusRequester(focus),
                textStyle = MaterialTheme.typography.displaySmall.copy(textAlign = TextAlign.Center),
                singleLine = true,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.NumberPassword)
            )
        }
        else -> Button({ Model.decide(activity, pending, Decision.ACCEPT) }, wide) { Text("Yes, it's me") }
    }
    Spacer(Modifier.height(8.dp))
    OutlinedButton({ Model.sheet = Sheet.Report(pending) }, wide) { Text("No, it's not me") }
}

@Composable
private fun ReportContent(activity: FragmentActivity, pending: Pending) {
    val wide = Modifier.fillMaxWidth().heightIn(min = 56.dp)
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        Icon(Icons.Filled.Warning, contentDescription = null, tint = MaterialTheme.colorScheme.error, modifier = Modifier.size(56.dp))
        Spacer(Modifier.height(12.dp))
        Text("Sign-in blocked", style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)
        Text(
            "Nobody got into ${pending.app}. If you didn't try to sign in, someone may know your password.",
            textAlign = TextAlign.Center,
            color = MaterialTheme.colorScheme.onSurfaceVariant
        )
    }
    Spacer(Modifier.height(24.dp))
    Model.sheetError?.let {
        Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
        Spacer(Modifier.height(8.dp))
    }
    Button(
        { Model.decide(activity, pending, Decision.REPORT) },
        wide,
        colors = ButtonDefaults.buttonColors(
            containerColor = MaterialTheme.colorScheme.error,
            contentColor = MaterialTheme.colorScheme.onError
        )
    ) { Text("Report to ${pending.account.name}") }
    Spacer(Modifier.height(8.dp))
    OutlinedButton({ Model.decide(activity, pending, Decision.DENY) }, wide) { Text("It was me, just cancel") }
    Spacer(Modifier.height(8.dp))
    Text(
        "Reporting tells your administrators and is logged as suspicious activity.",
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant
    )
}

@Composable
private fun Result(icon: ImageVector, tint: Color, title: String, detail: String, button: String) {
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(72.dp))
        Spacer(Modifier.height(12.dp))
        Text(title, style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)
        Text(detail, textAlign = TextAlign.Center, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Spacer(Modifier.height(24.dp))
        FilledTonalButton({ Model.sheet = null }, Modifier.fillMaxWidth().heightIn(min = 56.dp)) { Text(button) }
    }
}
