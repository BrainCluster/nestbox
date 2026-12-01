package org.nestbox.app

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp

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
    LazyColumn(
        modifier = modifier.fillMaxWidth().padding(horizontal = 16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        item { Text("Phone check", style = MaterialTheme.typography.headlineMedium, modifier = Modifier.padding(top = 16.dp)) }
        item {
            val failing = state.checks.count { it.state == DeviceChecks.State.FAIL }
            Text(
                when {
                    state.checks.isEmpty() -> "Checking…"
                    failing > 0 -> "Virtual phones will not run properly until " +
                        (if (failing == 1) "the problem below is" else "the problems below are") + " fixed."
                    else -> "This phone can run virtual phones."
                },
                modifier = Modifier.testTag("checks-summary"),
            )
        }
        if (state.busy) item { LinearProgressIndicator(Modifier.fillMaxWidth()) }
        state.message?.let { item { Text(it, modifier = Modifier.testTag("checks-message")) } }
        items(state.checks, key = { it.id.name }) { c -> CheckCard(c, state, actions) }
        item {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(bottom = 24.dp)) {
                Button(onClick = actions::done) { Text(if (state.firstRun) "Continue" else "Done") }
                OutlinedButton(onClick = actions::recheck, enabled = !state.busy) { Text("Check again") }
            }
        }
    }
}

@Composable
private fun CheckCard(c: DeviceChecks.Check, state: ChecksState, actions: ChecksActions) {
    val color = when (c.state) {
        DeviceChecks.State.PASS -> StatusColors.ok()
        DeviceChecks.State.WARN, DeviceChecks.State.UNKNOWN -> StatusColors.warn()
        DeviceChecks.State.FAIL -> MaterialTheme.colorScheme.error
    }
    Card(modifier = Modifier.fillMaxWidth().testTag("check-${c.id.name}")) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(c.title, style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
                Text(stateLabel(c.state), color = color, fontWeight = FontWeight.Bold)
            }
            Text(c.detail, style = MaterialTheme.typography.bodyMedium)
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
