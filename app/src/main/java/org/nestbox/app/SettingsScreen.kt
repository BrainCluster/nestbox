package org.nestbox.app

import androidx.compose.foundation.clickable
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.TextButton
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.ui.text.input.KeyboardType
import kotlin.math.roundToInt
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
    var mixSound by remember(c.id) { mutableStateOf(c.settings.mixSound) }
    var sensors by remember(c.id) { mutableStateOf(c.settings.sensors) }
    var rootForApps by remember(c.id) { mutableStateOf(c.settings.rootForApps) }
    var blockAds by remember(c.id) { mutableStateOf(c.settings.blockAds) }
    var translate32 by remember(c.id) { mutableStateOf(c.settings.translate32) }
    var angle by remember(c.id) { mutableStateOf(c.settings.angle) }
    var battery by remember(c.id) { mutableStateOf(c.settings.battery) }
    var batteryLevel by remember(c.id) { mutableStateOf(c.settings.batteryLevel) }
    var batteryCharging by remember(c.id) { mutableStateOf(c.settings.batteryCharging) }
    var gps by remember(c.id) { mutableStateOf(c.settings.gps) }
    var gpsLat by remember(c.id) { mutableStateOf(c.settings.gpsLat) }
    var gpsLng by remember(c.id) { mutableStateOf(c.settings.gpsLng) }
    var gpsAlt by remember(c.id) { mutableStateOf(c.settings.gpsAlt) }
    var screen by remember(c.id) { mutableStateOf(c.screen) }
    val settings = Library.Settings(
        gpu = gpu, clipboard = clipboard, microphone = microphone, mixSound = mixSound, sensors = sensors,
        rootForApps = rootForApps,
        blockAds = blockAds,
        translate32 = translate32,
        angle = angle,
        battery = battery, batteryLevel = batteryLevel, batteryCharging = batteryCharging,
        gps = gps, gpsLat = gpsLat, gpsLng = gpsLng, gpsAlt = gpsAlt,
    )
    val changed = name.trim() != c.name || settings != c.settings || screen != c.screen

    Scaffold(
        modifier = modifier,
        topBar = {
            BackTopBar(c.name, onBack = actions::close) {
                TextButton(
                    enabled = changed && name.isNotBlank(),
                    onClick = { actions.save(name.trim(), settings, screen) },
                ) { Text("Save") }
            }
        },
    ) { padding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .verticalScroll(rememberScrollState())
                .padding(start = 16.dp, end = 16.dp, bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            if (state.running) {
                Notice("Changes take effect when the virtual phone starts next.")
            }
            state.message?.let { Notice(it, Modifier.testTag("settings-message")) }
            OutlinedTextField(
                value = name,
                onValueChange = { name = it.take(40) },
                label = { Text("Name") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth().padding(top = 8.dp).testTag("settings-name"),
            )

            SectionHeading("Display")
            SwitchRow(
                "Use the phone's GPU",
                "Faster. Turn it off if the screen stays black or apps draw wrongly; the guest then draws in software.",
                gpu, "settings-gpu",
            ) { gpu = it }
            SwitchRow(
                "Use ANGLE on a Mali GPU",
                "Uses ANGLE on Vulkan on phones with a Mali GPU to fix black or striped " +
                    "graphics. If ANGLE is off or unavailable, the phone's own driver is used. " +
                    "Takes effect at the virtual phone's next start.",
                angle, "settings-angle",
            ) { angle = it }
            // Android lays its apps out again for a new size; nothing is lost.
            ScreenChoice(screen, state.hostScreen) { screen = it }

            SectionHeading("Shared with this phone")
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
                "Play sound beside other apps",
                "Music on this phone keeps playing while the virtual phone makes sound. " +
                    "Off: longer sound in the virtual phone pauses it, as an app on this phone would.",
                mixSound, "settings-mix-sound",
            ) { mixSound = it }
            SectionHeading("Motion sensors")
            Text(
                "What the virtual phone's accelerometer, gyroscope and compass report while its screen is shown. " +
                    "Host and Simulated take effect when the screen is opened again; No sensors at the virtual phone's next start.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            SensorsChoice(sensors, { sensors = it })

            SectionHeading("Battery")
            Text(
                "What the virtual phone reports as its battery. A change reaches a running virtual phone.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            BatteryChoice(battery, { battery = it })
            if (battery == Library.Settings.BATTERY_SIMULATED) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("Charge", style = MaterialTheme.typography.bodyLarge, modifier = Modifier.width(72.dp))
                    Slider(
                        value = batteryLevel.toFloat(),
                        onValueChange = { batteryLevel = it.roundToInt().coerceIn(0, 100) },
                        valueRange = 0f..100f,
                        steps = 0,
                        modifier = Modifier.weight(1f).testTag("battery-level"),
                    )
                    OutlinedTextField(
                        value = batteryLevel.toString(),
                        onValueChange = { v ->
                            v.filter { it.isDigit() }.take(3).toIntOrNull()?.let { batteryLevel = it.coerceIn(0, 100) }
                        },
                        singleLine = true,
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                        modifier = Modifier.width(76.dp).testTag("battery-level-field"),
                    )
                    Spacer(Modifier.width(4.dp))
                    Text("%", style = MaterialTheme.typography.bodyLarge)
                }
                SwitchRow(
                    "Charging",
                    "The simulated battery is plugged in and charging.",
                    batteryCharging, "battery-charging",
                ) { batteryCharging = it }
            }

            SectionHeading("Location")
            Text(
                "The position apps in the virtual phone get from GPS. Host sends this phone's location; " +
                    "Simulated reports the position below; off gives no position. Takes effect at the virtual phone's next start.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            GpsChoice(gps, { gps = it })
            if (gps == Library.Settings.GPS_SIMULATED) {
                CoordinateField(c.id, "Latitude", gpsLat, -90.0, 90.0, "gps-lat") { gpsLat = it }
                CoordinateField(c.id, "Longitude", gpsLng, -180.0, 180.0, "gps-lng") { gpsLng = it }
                CoordinateField(c.id, "Altitude (m)", gpsAlt, -1000.0, 20_000.0, "gps-alt") { gpsAlt = it }
            }

            SectionHeading("Apps")
            SwitchRow(
                "Block ad servers",
                "Apps in the virtual phone cannot reach known ad servers. Old games load faster: they no longer " +
                    "wait for ad servers that are gone. Off: apps reach them as on a phone.",
                blockAds, "settings-block-ads",
            ) { blockAds = it }
            SwitchRow(
                "Root access for apps",
                "Apps in the virtual phone can run su and act as its administrator. " +
                    "It gives no access to this phone. Off: su is hidden.",
                rootForApps, "settings-root",
            ) { rootForApps = it }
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
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.testTag("settings-translated"),
                )
            }

            SectionHeading("Logs")
            Text(
                "Saves the logs of this virtual phone as a zip file, for a bug report. " +
                    "They can contain the names of apps and websites used in it; look through them before sharing.",
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            OutlinedButton(onClick = actions::exportLogs, enabled = !state.exporting, modifier = Modifier.padding(top = 4.dp)) {
                Text("Export logs…")
            }
            if (state.exporting) LinearProgressIndicator(Modifier.fillMaxWidth())
        }
    }
}

/** A line of news at the top: the outcome of a save, or that it waits for a restart. */
@Composable
private fun Notice(text: String, modifier: Modifier = Modifier) {
    Surface(
        color = MaterialTheme.colorScheme.secondaryContainer,
        shape = RoundedCornerShape(12.dp),
        modifier = modifier.fillMaxWidth().padding(top = 8.dp),
    ) {
        Text(text, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(12.dp))
    }
}

@Composable
private fun SwitchRow(title: String, detail: String, checked: Boolean, tag: String, onChange: (Boolean) -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .clickable { onChange(!checked) }
            .padding(vertical = 8.dp),
    ) {
        Column(Modifier.weight(1f).padding(end = 16.dp)) {
            Text(title, style = MaterialTheme.typography.bodyLarge)
            Text(detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        Switch(checked = checked, onCheckedChange = onChange, modifier = Modifier.testTag(tag))
    }
}

/**
 * The battery mode as radio buttons, tagged `battery-host`, `battery-simulated`
 * and `battery-off`: the phone's battery (as before), a simulated one with a
 * chosen charge and charging state, or no battery.
 */
@Composable
private fun BatteryChoice(selected: String, onSelect: (String) -> Unit) {
    val options = listOf(
        Library.Settings.BATTERY_HOST to ("Use the phone's battery" to "The virtual phone's charge and charging state follow this phone."),
        Library.Settings.BATTERY_SIMULATED to ("Simulated battery" to "The virtual phone shows the charge and charging state set here."),
        Library.Settings.BATTERY_OFF to ("No battery" to "The virtual phone has no battery."),
    )
    Column {
        for ((mode, labels) in options) {
            val (title, detail) = labels
            Row(
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier.fillMaxWidth()
                    .selectable(selected = mode == selected, onClick = { onSelect(mode) })
                    .testTag("battery-$mode"),
            ) {
                RadioButton(selected = mode == selected, onClick = { onSelect(mode) })
                Column(Modifier.weight(1f).padding(end = 8.dp)) {
                    Text(title, style = MaterialTheme.typography.bodyLarge)
                    Text(detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
    }
}

/**
 * The motion-sensor mode as radio buttons, tagged `sensors-host`,
 * `sensors-simulated` and `sensors-off`: the phone's sensors (the default,
 * as before), fixed simulated readings (a phone lying still; the phone's
 * sensors are not read), or no sensors.
 */
@Composable
private fun SensorsChoice(selected: String, onSelect: (String) -> Unit) {
    val options = listOf(
        Library.Settings.SENSORS_HOST to (
            "Use the phone's sensors" to
                "Apps in the virtual phone read this phone's accelerometer, gyroscope and compass while its screen is shown."
            ),
        Library.Settings.SENSORS_SIMULATED to (
            "Simulated sensors" to
                "Apps get fixed readings instead: a phone lying still, pointing north. This phone's sensors are not read."
            ),
        Library.Settings.SENSORS_OFF to (
            "No sensors" to "The virtual phone has no motion sensors."
            ),
    )
    Column {
        for ((mode, labels) in options) {
            val (title, detail) = labels
            Row(
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier.fillMaxWidth()
                    .selectable(selected = mode == selected, onClick = { onSelect(mode) })
                    .testTag("sensors-$mode"),
            ) {
                RadioButton(selected = mode == selected, onClick = { onSelect(mode) })
                Column(Modifier.weight(1f).padding(end = 8.dp)) {
                    Text(title, style = MaterialTheme.typography.bodyLarge)
                    Text(detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
    }
}

/**
 * The GPS mode as radio buttons, tagged `gps-simulated` and `gps-off`: a
 * simulated position reported to the guest, or no position.
 */
@Composable
private fun GpsChoice(selected: String, onSelect: (String) -> Unit) {
    val options = listOf(
        Library.Settings.GPS_HOST to (
            "Use the phone's location" to
                "Apps in the virtual phone see this phone's location as GPS fixes while it runs. " +
                "Nestbox asks for the location permission when this is chosen."
            ),
        Library.Settings.GPS_SIMULATED to (
            "Simulated GPS" to
                "Apps in the virtual phone see the position set below as GPS fixes. This phone's location is not used."
            ),
        Library.Settings.GPS_OFF to ("No GPS" to "The virtual phone gets no position from GPS."),
    )
    Column {
        for ((mode, labels) in options) {
            val (title, detail) = labels
            Row(
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier.fillMaxWidth()
                    .selectable(selected = mode == selected, onClick = { onSelect(mode) })
                    .testTag("gps-$mode"),
            ) {
                RadioButton(selected = mode == selected, onClick = { onSelect(mode) })
                Column(Modifier.weight(1f).padding(end = 8.dp)) {
                    Text(title, style = MaterialTheme.typography.bodyLarge)
                    Text(detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
    }
}

/**
 * A signed decimal number for the simulated GPS position: the text is kept
 * while it is being typed, and only a finite number within [min]..[max]
 * replaces the value; anything else keeps the last valid one.
 *
 * The text starts from [value] for each [key] (the virtual phone), not at
 * every value change: typing a longitude between -1 and 0 goes through
 * "-0", which parses as -0.0; formatting that again would drop the minus.
 */
@Composable
private fun CoordinateField(key: Any, label: String, value: Double, min: Double, max: Double, tag: String, onChange: (Double) -> Unit) {
    var text by remember(key) { mutableStateOf(formatCoordinate(value)) }
    val parsed = text.trim().toDoubleOrNull()?.takeIf { it.isFinite() && it in min..max }
    val bad = parsed == null
    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth()) {
        OutlinedTextField(
            value = text,
            onValueChange = { v ->
                val filtered = v.filter { it.isDigit() || it == '.' || it == '-' || it == '+' }.take(12)
                text = filtered
                filtered.trim().toDoubleOrNull()?.takeIf { it.isFinite() && it in min..max }?.let(onChange)
            },
            label = { Text(label) },
            singleLine = true,
            isError = bad,
            supportingText = if (bad) {
                { Text("A number from $min to $max") }
            } else null,
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
            modifier = Modifier.fillMaxWidth().testTag(tag),
        )
    }
}

/** A coordinate with up to six decimals and no needless trailing zeros. */
private fun formatCoordinate(v: Double): String {
    val s = String.format(java.util.Locale.US, "%.6f", v).trimEnd('0').trimEnd('.')
    return if (s == "-0") "0" else s
}
