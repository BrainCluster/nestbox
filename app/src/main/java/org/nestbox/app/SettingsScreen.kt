package org.nestbox.app

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp

/** One virtual phone's settings screen (cards K7, K8). */
data class SettingsState(
    val container: Library.Container,
    val running: Boolean = false,
    /** Exporting the logs. */
    val exporting: Boolean = false,
    /** The outcome of the last save or export. */
    val message: String? = null,
    /** This phone's screen, if a guest can have it (card K8). */
    val hostScreen: Library.Screen? = null,
    /** This phone runs 32-bit code itself ([Vm.host32Bit]). */
    val host32Bit: Boolean = true,
    /** The APK has `nb-a32` ([Vm.canTranslate32]). */
    val canTranslate32: Boolean = false,
)

interface SettingsActions {
    fun save(name: String, settings: Library.Settings, screen: Library.Screen)
    fun exportLogs()
    fun close()
}

@Composable
fun SettingsScreen(state: SettingsState, actions: SettingsActions, modifier: Modifier = Modifier) {
    val c = state.container
    var name by remember(c.id) { mutableStateOf(c.name) }
    var gpu by remember(c.id) { mutableStateOf(c.settings.gpu) }
    var clipboard by remember(c.id) { mutableStateOf(c.settings.clipboard) }
    var microphone by remember(c.id, c.settings.microphone) { mutableStateOf(c.settings.microphone) }
    var sensors by remember(c.id) { mutableStateOf(c.settings.sensors) }
    var rootForApps by remember(c.id) { mutableStateOf(c.settings.rootForApps) }
    var blockAds by remember(c.id) { mutableStateOf(c.settings.blockAds) }
    var translate32 by remember(c.id) { mutableStateOf(c.settings.translate32) }
    var screen by remember(c.id) { mutableStateOf(c.screen) }
    val settings = Library.Settings(
        gpu = gpu, clipboard = clipboard, microphone = microphone, sensors = sensors, rootForApps = rootForApps,
        blockAds = blockAds,
        translate32 = translate32,
    )
    val changed = name.trim() != c.name || settings != c.settings || screen != c.screen

    Column(
        modifier = modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(c.name, style = MaterialTheme.typography.headlineMedium)
        OutlinedTextField(
            value = name,
            onValueChange = { name = it.take(40) },
            label = { Text("Name") },
            singleLine = true,
            modifier = Modifier.fillMaxWidth().testTag("settings-name"),
        )
        SwitchRow(
            "Use the phone's GPU",
            "Faster. Turn it off if the screen stays black or apps draw wrongly; the guest then draws in software.",
            gpu, "settings-gpu",
        ) { gpu = it }
        SwitchRow(
            "Share the clipboard",
            "Text copied in the virtual phone can be pasted on the phone, and the other way round.",
            clipboard, "settings-clipboard",
        ) { clipboard = it }
        SwitchRow(
            "Use the microphone",
            "Apps in the virtual phone can record from this phone's microphone while they record. " +
                "Off: they record silence.",
            microphone, "settings-microphone",
        ) { microphone = it }
        SwitchRow(
            "Use motion sensors",
            "Apps in the virtual phone can read this phone's accelerometer, gyroscope and compass while its " +
                "screen is shown, for games steered by tilting. Off: it has no motion sensors.",
            sensors, "settings-sensors",
        ) { sensors = it }
        SwitchRow(
            "Root access for apps",
            "Apps in the virtual phone can run su and act as its administrator. " +
                "It gives no access to this phone. Off: su is hidden.",
            rootForApps, "settings-root",
        ) { rootForApps = it }
        SwitchRow(
            "Block ad servers",
            "Apps in the virtual phone cannot reach known ad servers. Old games load faster: they no longer " +
                "wait for ad servers that are gone. Off: apps reach them as on a phone.",
            blockAds, "settings-block-ads",
        ) { blockAds = it }
        // Only for systems with 32-bit code (arm32-translation.md section 3.8).
        if (c.needs32Bit && state.canTranslate32 && state.host32Bit) {
            SwitchRow(
                "Translate 32-bit code",
                "Runs the system's 32-bit code through Nestbox's translator instead of this phone's own " +
                    "32-bit support. Slower: turn it on only if 32-bit apps crash for no other reason.",
                translate32, "settings-translate32",
            ) { translate32 = it }
        } else if (c.needs32Bit && state.canTranslate32) {
            Text(
                "This phone has no 32-bit support: the system's 32-bit code runs translated, which is slower.",
                style = MaterialTheme.typography.bodySmall,
                modifier = Modifier.testTag("settings-translated"),
            )
        }
        // Android lays its apps out again for a new size; nothing is lost.
        ScreenChoice(screen, state.hostScreen) { screen = it }
        if (state.running) {
            Text("Changes take effect when the virtual phone starts next.", style = MaterialTheme.typography.bodySmall)
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(
                enabled = changed && name.isNotBlank(),
                onClick = { actions.save(name.trim(), settings, screen) },
            ) { Text("Save") }
            OutlinedButton(onClick = actions::close) { Text("Close") }
        }

        Text("Logs", style = MaterialTheme.typography.titleMedium, modifier = Modifier.padding(top = 16.dp))
        Text(
            "Saves the logs of this virtual phone as a zip file, for a bug report. " +
                "They can contain the names of apps and websites used in it; look through them before sharing.",
            style = MaterialTheme.typography.bodyMedium,
        )
        OutlinedButton(onClick = actions::exportLogs, enabled = !state.exporting) { Text("Export logs…") }
        if (state.exporting) LinearProgressIndicator(Modifier.fillMaxWidth())
        state.message?.let { Text(it, modifier = Modifier.testTag("settings-message")) }
    }
}

@Composable
private fun SwitchRow(title: String, detail: String, checked: Boolean, tag: String, onChange: (Boolean) -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f).padding(end = 12.dp)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            Text(detail, style = MaterialTheme.typography.bodySmall)
        }
        Switch(checked = checked, onCheckedChange = onChange, modifier = Modifier.testTag(tag))
    }
}
