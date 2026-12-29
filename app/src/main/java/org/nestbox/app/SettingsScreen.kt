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
import androidx.compose.ui.res.stringResource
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
                ) { Text(stringResource(R.string.action_save)) }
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
                Notice(stringResource(R.string.settings_changes_next))
            }
            state.message?.let { Notice(it, Modifier.testTag("settings-message")) }
            OutlinedTextField(
                value = name,
                onValueChange = { name = it.take(40) },
                label = { Text(stringResource(R.string.settings_name)) },
                singleLine = true,
                modifier = Modifier.fillMaxWidth().padding(top = 8.dp).testTag("settings-name"),
            )

            SectionHeading(stringResource(R.string.settings_display))
            SwitchRow(
                stringResource(R.string.settings_gpu_title),
                stringResource(R.string.settings_gpu_detail),
                gpu, "settings-gpu",
            ) { gpu = it }
            SwitchRow(
                stringResource(R.string.settings_angle_title),
                stringResource(R.string.settings_angle_detail),
                angle, "settings-angle",
            ) { angle = it }
            // Android lays its apps out again for a new size; nothing is lost.
            ScreenChoice(screen, state.hostScreen) { screen = it }

            SectionHeading(stringResource(R.string.settings_shared))
            SwitchRow(
                stringResource(R.string.settings_clipboard_title),
                stringResource(R.string.settings_clipboard_detail),
                clipboard, "settings-clipboard",
            ) { clipboard = it }
            SwitchRow(
                stringResource(R.string.settings_microphone_title),
                stringResource(R.string.settings_microphone_detail),
                microphone, "settings-microphone",
            ) { microphone = it }
            SwitchRow(
                stringResource(R.string.settings_mix_sound_title),
                stringResource(R.string.settings_mix_sound_detail),
                mixSound, "settings-mix-sound",
            ) { mixSound = it }
            SectionHeading(stringResource(R.string.settings_motion_title))
            Text(
                stringResource(R.string.settings_motion_detail),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            SensorsChoice(sensors, { sensors = it })

            SectionHeading(stringResource(R.string.settings_battery_title))
            Text(
                stringResource(R.string.settings_battery_detail),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            BatteryChoice(battery, { battery = it })
            if (battery == Library.Settings.BATTERY_SIMULATED) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(stringResource(R.string.settings_battery_charge), style = MaterialTheme.typography.bodyLarge, modifier = Modifier.width(72.dp))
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
                    stringResource(R.string.settings_battery_charging_title),
                    stringResource(R.string.settings_battery_charging_detail),
                    batteryCharging, "battery-charging",
                ) { batteryCharging = it }
            }

            SectionHeading(stringResource(R.string.settings_location_title))
            Text(
                stringResource(R.string.settings_location_detail),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            GpsChoice(gps, { gps = it })
            if (gps == Library.Settings.GPS_SIMULATED) {
                CoordinateField(c.id, stringResource(R.string.settings_gps_latitude), gpsLat, -90.0, 90.0, "gps-lat") { gpsLat = it }
                CoordinateField(c.id, stringResource(R.string.settings_gps_longitude), gpsLng, -180.0, 180.0, "gps-lng") { gpsLng = it }
                CoordinateField(c.id, stringResource(R.string.settings_gps_altitude), gpsAlt, -1000.0, 20_000.0, "gps-alt") { gpsAlt = it }
            }

            SectionHeading(stringResource(R.string.settings_apps))
            SwitchRow(
                stringResource(R.string.settings_block_ads_title),
                stringResource(R.string.settings_block_ads_detail),
                blockAds, "settings-block-ads",
            ) { blockAds = it }
            SwitchRow(
                stringResource(R.string.settings_root_title),
                stringResource(R.string.settings_root_detail),
                rootForApps, "settings-root",
            ) { rootForApps = it }
            // Only for systems with 32-bit code (arm32-translation.md section 3.8).
            if (c.needs32Bit && state.canTranslate32 && state.host32Bit) {
                SwitchRow(
                    stringResource(R.string.settings_translate32_title),
                    stringResource(R.string.settings_translate32_detail),
                    translate32, "settings-translate32",
                ) { translate32 = it }
            } else if (c.needs32Bit && state.canTranslate32) {
                Text(
                    stringResource(R.string.settings_translated32_note),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.testTag("settings-translated"),
                )
            }

            SectionHeading(stringResource(R.string.settings_logs_title))
            Text(
                stringResource(R.string.settings_logs_note),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            OutlinedButton(onClick = actions::exportLogs, enabled = !state.exporting, modifier = Modifier.padding(top = 4.dp)) {
                Text(stringResource(R.string.settings_export_logs))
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
        Library.Settings.BATTERY_HOST to (
            stringResource(R.string.settings_battery_host_title) to
                stringResource(R.string.settings_battery_host_detail)
            ),
        Library.Settings.BATTERY_SIMULATED to (
            stringResource(R.string.settings_battery_sim_title) to
                stringResource(R.string.settings_battery_sim_detail)
            ),
        Library.Settings.BATTERY_OFF to (
            stringResource(R.string.settings_battery_off_title) to
                stringResource(R.string.settings_battery_off_detail)
            ),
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
            stringResource(R.string.settings_sensors_host_title) to
                stringResource(R.string.settings_sensors_host_detail)
            ),
        Library.Settings.SENSORS_SIMULATED to (
            stringResource(R.string.settings_sensors_sim_title) to
                stringResource(R.string.settings_sensors_sim_detail)
            ),
        Library.Settings.SENSORS_OFF to (
            stringResource(R.string.settings_sensors_off_title) to
                stringResource(R.string.settings_sensors_off_detail)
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
            stringResource(R.string.settings_gps_host_title) to
                stringResource(R.string.settings_gps_host_detail)
            ),
        Library.Settings.GPS_SIMULATED to (
            stringResource(R.string.settings_gps_sim_title) to
                stringResource(R.string.settings_gps_sim_detail)
            ),
        Library.Settings.GPS_OFF to (
            stringResource(R.string.settings_gps_off_title) to
                stringResource(R.string.settings_gps_off_detail)
            ),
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
                { Text(stringResource(R.string.settings_number_range, min, max)) }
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
