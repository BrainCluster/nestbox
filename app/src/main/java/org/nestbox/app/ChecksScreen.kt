package org.nestbox.app

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.Scaffold
import androidx.compose.ui.Alignment
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import org.nestbox.app.adb.PairState

/** Everything the phone check shows (card K6). */
data class ChecksState(
    val checks: List<DeviceChecks.Check> = emptyList(),
    /** A `su` binary exists. */
    val root: Boolean = false,
    val shizuku: ShizukuShell.State = ShizukuShell.State.NOT_INSTALLED,
    /** A root or Shizuku command is running. */
    val busy: Boolean = false,
    /** The outcome of the last fix, or why it failed. */
    val message: String? = null,
    /** Opened by itself on the app's first start. */
    val firstRun: Boolean = false,
    /** Wireless-debugging pairing progress (background process limit). */
    val pair: PairState = PairState.Idle,
    /** The pairing dialog is open. */
    val pairing: Boolean = false,
)

enum class Via { ROOT, SHIZUKU }

/** What the phone check asks for; the activity does it. */
interface ChecksActions {
    /** Read the setting behind [check] through [via]; also change it when [fix]. */
    fun shell(check: DeviceChecks.Id, via: Via, fix: Boolean)
    fun copyCommands(text: String)
    fun requestBatteryExemption()
    fun recheck()
    fun done()
    /** Opens the pairing dialog and starts looking for the Wireless debugging pairing screen. */
    fun startPairing()
    /** Opens the phone's Developer options at the Wireless debugging switch. */
    fun openWirelessSettings()
    /** Pairs with the 6-digit code shown by Settings. */
    fun submitPairingCode(code: String)
    fun cancelPairing()
}

/** The words for a state; also what the UI tests look for. */
fun stateLabel(s: DeviceChecks.State) = when (s) {
    DeviceChecks.State.PASS -> "OK"
    DeviceChecks.State.WARN -> "Advice"
    DeviceChecks.State.FAIL -> "Problem"
    DeviceChecks.State.UNKNOWN -> "Not known"
}

@Composable
fun ChecksScreen(state: ChecksState, actions: ChecksActions, modifier: Modifier = Modifier) {
    Scaffold(modifier = modifier, topBar = { BackTopBar("Phone check", onBack = actions::done) }) { padding ->
        LazyColumn(
            modifier = Modifier.fillMaxSize().padding(padding),
            contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            item {
                val failing = state.checks.count { it.state == DeviceChecks.State.FAIL }
                val ok = state.checks.isNotEmpty() && failing == 0
                Card(
                    colors = CardDefaults.cardColors(
                        containerColor = if (failing > 0) MaterialTheme.colorScheme.errorContainer else MaterialTheme.colorScheme.primaryContainer,
                    ),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Row(Modifier.padding(16.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        Icon(
                            if (failing > 0) Icons.Filled.Warning else if (ok) Icons.Filled.CheckCircle else Icons.Filled.Info,
                            contentDescription = null,
                        )
                        Text(
                            when {
                                state.checks.isEmpty() -> "Checking…"
                                failing > 0 -> "Virtual phones will not run properly until " +
                                    (if (failing == 1) "the problem below is" else "the problems below are") + " fixed."
                                else -> "This phone can run virtual phones."
                            },
                            style = MaterialTheme.typography.bodyLarge,
                            modifier = Modifier.testTag("checks-summary"),
                        )
                    }
                }
            }
            if (state.busy) item { LinearProgressIndicator(Modifier.fillMaxWidth()) }
            state.message?.let { item { Text(it, modifier = Modifier.testTag("checks-message")) } }
            items(state.checks, key = { it.id.name }) { c -> CheckCard(c, state, actions) }
            item {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(onClick = actions::done) { Text(if (state.firstRun) "Continue" else "Done") }
                    OutlinedButton(onClick = actions::recheck, enabled = !state.busy) { Text("Check again") }
                }
            }
        }
    }
    if (state.pairing) PairingDialog(state, actions)
}

@Composable
private fun CheckCard(c: DeviceChecks.Check, state: ChecksState, actions: ChecksActions) {
    val color = when (c.state) {
        DeviceChecks.State.PASS -> StatusColors.ok()
        DeviceChecks.State.WARN, DeviceChecks.State.UNKNOWN -> StatusColors.warn()
        DeviceChecks.State.FAIL -> MaterialTheme.colorScheme.error
    }
    Card(
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow),
        modifier = Modifier.fillMaxWidth().testTag("check-${c.id.name}"),
    ) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                Icon(
                    when (c.state) {
                        DeviceChecks.State.PASS -> Icons.Filled.CheckCircle
                        DeviceChecks.State.FAIL -> Icons.Filled.Warning
                        else -> Icons.Filled.Info
                    },
                    contentDescription = null,
                    tint = color,
                    modifier = Modifier.size(20.dp),
                )
                Text(c.title, style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
                Text(stateLabel(c.state), color = color, fontWeight = FontWeight.Bold)
            }
            Text(c.detail, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            when (c.fix) {
                DeviceChecks.Fix.SHELL -> ShellFix(c, state, actions)
                DeviceChecks.Fix.BATTERY_DIALOG -> OutlinedButton(onClick = actions::requestBatteryExemption) {
                    Text("Allow…")
                }
                null -> {}
            }
        }
    }
}

@Composable
private fun ShellFix(c: DeviceChecks.Check, state: ChecksState, actions: ChecksActions) {
    // Unknown: read it first; it may already be fine. A problem: change it.
    val fix = c.state == DeviceChecks.State.FAIL
    val verb = if (fix) "Fix" else "Check"
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        // Wireless debugging is offered only for the phantom-process limit.
        if (c.id == DeviceChecks.Id.PHANTOM) {
            Button(onClick = actions::startPairing, enabled = !state.busy) {
                Text("$verb with Wireless debugging")
            }
        }
        if (state.root) {
            Button(onClick = { actions.shell(c.id, Via.ROOT, fix) }, enabled = !state.busy) { Text("$verb with root") }
        }
        if (state.shizuku != ShizukuShell.State.NOT_INSTALLED) {
            Button(onClick = { actions.shell(c.id, Via.SHIZUKU, fix) }, enabled = !state.busy) { Text("$verb with Shizuku") }
        }
    }
    val adb = c.commands.joinToString("\n") { "adb shell $it" }
    Text(
        if (state.root || state.shizuku != ShizukuShell.State.NOT_INSTALLED) "Or from a computer:"
        else "Without root or Shizuku, run this from a computer with adb:",
        style = MaterialTheme.typography.bodySmall,
    )
    SelectionContainer {
        Text(
            adb,
            fontFamily = FontFamily.Monospace,
            style = MaterialTheme.typography.bodySmall,
            modifier = Modifier.testTag("adb-${c.id.name}"),
        )
    }
    TextButton(onClick = { actions.copyCommands(adb) }) { Text("Copy commands") }
}

/** Wireless debugging pairing: the code is typed here (split screen) or in the notification. */
@Composable
private fun PairingDialog(state: ChecksState, actions: ChecksActions) {
    var code by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = actions::cancelPairing,
        title = { Text("Background process limit") },
        text = {
            Column(
                modifier = Modifier.verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Text(
                    "One virtual phone runs more than 32 background processes, so Android would stop it. " +
                        "Nestbox turns this limit off through the phone's own Wireless debugging, with no computer.",
                )
                Text(
                    "This gives Nestbox shell access to the phone for a moment: it runs only the fixed commands " +
                        "that lift this limit (the same as the root and Shizuku buttons) and then deletes its ADB key. " +
                        "Nothing else is run.",
                )
                listOf(
                    "Connect to Wi-Fi.",
                    "In Wireless debugging, turn it on and tap \"Pair device with pairing code\".",
                    "Type the 6-digit code in the Nestbox notification, or here in split screen.",
                ).forEachIndexed { i, step ->
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text("${i + 1}", fontWeight = FontWeight.Bold)
                        Text(step)
                    }
                }
                val status = when (val s = state.pair) {
                    PairState.Idle -> null
                    PairState.Searching -> "Waiting for the pairing screen…"
                    is PairState.Ready -> "Found the pairing screen · port ${s.port}"
                    is PairState.Working -> s.step
                    PairState.Done -> "Done · limit is off"
                    is PairState.Failed -> s.message
                }
                status?.let {
                    Text(
                        it,
                        color = if (state.pair is PairState.Failed) MaterialTheme.colorScheme.error
                        else MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                if (state.pair is PairState.Done) {
                    Text(
                        "Wireless debugging is not needed any more. In Developer options › Wireless debugging, " +
                            "turn it off and forget Nestbox's pairing there. Nestbox has deleted its ADB key.",
                    )
                }
                when (state.pair) {
                    PairState.Done -> {}
                    is PairState.Ready, is PairState.Failed -> {
                        OutlinedTextField(
                            value = code,
                            onValueChange = { code = it.filter(Char::isDigit).take(6) },
                            singleLine = true,
                            label = { Text("Pairing code") },
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.NumberPassword),
                        )
                    }
                    else -> {}
                }
            }
        },
        confirmButton = {
            when (state.pair) {
                PairState.Done -> TextButton(onClick = actions::cancelPairing) { Text("Close") }
                is PairState.Ready, is PairState.Failed -> Button(
                    onClick = { if (code.length == 6) actions.submitPairingCode(code) },
                    enabled = code.length == 6,
                ) { Text("Pair") }
                is PairState.Working -> {}
                else -> Button(onClick = actions::openWirelessSettings) { Text("Open Wireless debugging") }
            }
        },
        dismissButton = {
            if (state.pair !is PairState.Done) {
                TextButton(onClick = actions::cancelPairing) { Text("Cancel") }
            }
        },
    )
}
