package org.nestbox.app

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.BatteryManager
import android.os.FileObserver
import android.os.Handler
import android.os.HandlerThread
import android.util.Log
import java.io.File
import java.io.IOException

/**
 * Gives the guest its battery (docs/specs/container-layout.md section 2.3).
 * The supervisor serves the container's `power_supply` directory as the
 * guest's `/sys/class/power_supply`, which the guest's healthd polls; this
 * keeps its files at the right values. Runs in the `:vm` process while a
 * guest runs.
 *
 * The battery's mode is the container's setting ([Library.Settings.battery]):
 * `host` follows this phone's `ACTION_BATTERY_CHANGED` broadcasts (as before),
 * `simulated` shows the chosen charge and charging state without reading the
 * phone's battery, and `off` means the guest has no battery.
 *
 * Everything is event-driven: the phone's battery broadcasts and a
 * [FileObserver] on the container's folder (`container.json`). Nothing is
 * polled. In `host` mode no command is sent to the guest at all: its healthd
 * reads the files on its own schedule, as it always has, so temperature,
 * voltage and health keep following the phone. A change of mode while the
 * guest runs is told to the guest's BatteryService with a shell command
 * (`cmd battery set` from Android 8.0, `dumpsys battery set` before that),
 * and switching back to `host` sends one `reset` so it follows healthd again.
 */
object BatterySync {
    private const val TAG = "NestboxBattery"

    /** Tries for one state before giving up (the files are already right). */
    private const val MAX_ATTEMPTS = 3
    private const val RETRY_MS = 2_000L

    /**
     * Android 8.0 (API 26) is the first with `cmd battery`, and the first
     * whose BatteryService can take `present` (`0`: no battery). Before it
     * only `dumpsys battery set ac|usb|wireless|status|level|invalid` and
     * `reset` exist: Android 4.4 and 5.1 have no `cmd` at all, and 7.1's
     * `cmd battery set` prints "Unknown set option: present" (with exit
     * code 0) and leaves the battery present.
     */
    private const val API_CMD_BATTERY = 26

    private const val CONTAINER_JSON = "container.json"

    /** Output fragments of a shell command that did not do what was asked. */
    private val FAILURE_WORDS = listOf(
        "Unknown set option", "Unknown get option", "not found", "Bad value", "No property",
        "No value specified", "Can't find service", "Exception",
    )

    @Volatile
    private var session: Session? = null

    /** Writes the current values, then follows changes. Main thread. */
    fun connect(context: Context, containerDir: File) {
        disconnect()
        val s = Session(context.applicationContext, containerDir)
        session = s
        s.start()
    }

    /** Main thread. The files keep the last values. */
    fun disconnect() {
        val s = session
        session = null
        s?.close()
    }

    /**
     * One connection to a container: its receiver, its file observer and its
     * worker thread. A closed session is never reused, so a command still
     * running for an old guest cannot touch a new one's state.
     */
    private class Session(private val app: Context, private val dir: File) {
        private val thread = HandlerThread("nb-battery").apply { start() }
        private val handler = Handler(thread.looper)

        private val receiver = object : BroadcastReceiver() {
            override fun onReceive(c: Context, intent: Intent) {
                handler.post { onBatteryChanged(intent) }
            }
        }

        private var observer: FileObserver? = null
        private var lastIntent: Intent? = null

        /** The mode and key of the values the guest's BatteryService reflects. */
        private var appliedMode: String? = null
        private var appliedKey: String? = null

        /** The guest's BatteryService was frozen by our `set` commands and needs `reset`. */
        private var frozen = false

        /** A state tried [MAX_ATTEMPTS] times and given up, so it is not retried until it changes. */
        private var givenUpMode: String? = null
        private var givenUpKey: String? = null
        private var attempts = 0
        private var attemptKey: String? = null

        fun start() {
            // The broadcast is sticky: the current state comes back at once.
            val sticky = app.registerReceiver(receiver, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
            handler.post { initialize(sticky) }
        }

        fun close() {
            handler.removeCallbacksAndMessages(null)
            thread.quitSafely()
            try {
                observer?.stopWatching()
            } catch (_: Exception) {
            }
            observer = null
            try {
                app.unregisterReceiver(receiver)
            } catch (_: IllegalArgumentException) {
            }
        }

        private fun initialize(sticky: Intent?) {
            lastIntent = sticky
            // The Settings screen writes container.json (a temporary file, then a rename).
            val o = object : FileObserver(
                dir,
                FileObserver.MOVED_TO or FileObserver.CLOSE_WRITE or FileObserver.DELETE or FileObserver.MOVED_FROM,
            ) {
                override fun onEvent(event: Int, name: String?) {
                    if (name == null || name == CONTAINER_JSON) handler.post { onSettingsChanged() }
                }
            }
            observer = o
            o.startWatching()
            val settings = Library.settings(dir)
            write(settings, sticky)
            // Nothing is told to the guest yet: it is starting, and its healthd
            // reads the files above at boot (this also covers a cold start in
            // simulated or off mode).
            appliedMode = settings.battery
            appliedKey = guestKey(settings, sticky)
        }

        /** A phone battery broadcast. Only host mode uses it; the files follow the phone. */
        private fun onBatteryChanged(intent: Intent) {
            lastIntent = intent
            val settings = Library.settings(dir)
            if (settings.battery != Library.Settings.BATTERY_HOST) return
            write(settings, intent)
            if (appliedMode == Library.Settings.BATTERY_HOST) appliedKey = guestKey(settings, intent)
        }

        /** `container.json` changed: apply the battery setting if it changed. */
        private fun onSettingsChanged() {
            val settings = Library.settings(dir)
            write(settings, lastIntent)
            val key = guestKey(settings, lastIntent)
            if (settings.battery == appliedMode) {
                if (settings.battery == Library.Settings.BATTERY_HOST) {
                    // Host follows healthd; the files already have the phone's values.
                    appliedKey = key
                    return
                }
                if (key == appliedKey) return
            }
            if (settings.battery == givenUpMode && key == givenUpKey) return
            apply(settings, key)
        }

        /** Tells the running guest [settings]'s battery; retries a few times on failure. */
        private fun apply(settings: Library.Settings, key: String) {
            if (key != givenUpKey || settings.battery != givenUpMode) {
                givenUpKey = null
                givenUpMode = null
            }
            if (key != attemptKey) {
                attemptKey = key
                attempts = 0
            }
            val api = Library.containerApi(dir)
            val mode = settings.battery
            if (mode == Library.Settings.BATTERY_HOST) {
                // Host sends no `set`: only let healthd deliver readings again if frozen.
                if (!frozen) {
                    applied(mode, key)
                    return
                }
                if (runGuest(guestResetCommand(api))) {
                    frozen = false
                    applied(mode, key)
                    Log.i(TAG, "battery host: following healthd again (reset)")
                } else {
                    failed(mode, key)
                }
                return
            }
            val commands = guestSetCommands(api, mode, settings.batteryLevel, settings.batteryCharging)
            if (commands.isEmpty()) {
                // A version that cannot take the battery away (off before Android 8.0):
                // leave its level alone. If we had frozen it in another mode, let healthd
                // deliver the files again.
                if (!frozen) {
                    applied(mode, key)
                    return
                }
                if (runGuest(guestResetCommand(api))) {
                    frozen = false
                    applied(mode, key)
                    Log.i(TAG, "battery $mode: not supported on API $api; left the level alone, reset")
                } else {
                    failed(mode, key)
                }
                return
            }
            // A `set` command freezes BatteryService; remember that even if the shell fails part way.
            frozen = true
            if (runGuest(commands.joinToString(" && "))) {
                applied(mode, key)
                Log.i(TAG, "battery $mode: told the guest (API $api)")
            } else {
                failed(mode, key)
            }
        }

        private fun applied(mode: String, key: String) {
            appliedMode = mode
            appliedKey = key
            attempts = 0
            givenUpKey = null
            givenUpMode = null
        }

        private fun failed(mode: String, key: String) {
            attempts++
            if (attempts >= MAX_ATTEMPTS) {
                Log.w(TAG, "battery $mode: giving up after $attempts attempts")
                givenUpMode = mode
                givenUpKey = key
                // Treated as handled for this state; a different state is tried again.
                appliedMode = mode
                appliedKey = key
                attempts = 0
            } else {
                handler.postDelayed({ retry(key) }, RETRY_MS)
            }
        }

        private fun retry(expectedKey: String) {
            val settings = Library.settings(dir)
            val key = guestKey(settings, lastIntent)
            if (key != expectedKey) {
                onSettingsChanged()
                return
            }
            if (settings.battery == appliedMode && key == appliedKey) return
            apply(settings, key)
        }

        /** Runs [command] in the guest; false if it failed or said it did not understand. */
        private fun runGuest(command: String): Boolean {
            val r = GuestShell.run(app, listOf("/system/bin/sh", "-c", command), 15, dir.name)
            val bad = r.exitCode != 0 || FAILURE_WORDS.any { r.output.contains(it) }
            if (bad) Log.w(TAG, "battery command failed (${r.exitCode}): ${r.output.trim().take(160)}")
            return !bad
        }

        /** The power supply files for [settings], reading the phone only in host mode. */
        private fun write(settings: Library.Settings, intent: Intent?) {
            val files = when (settings.battery) {
                Library.Settings.BATTERY_SIMULATED -> simulatedFiles(settings)
                Library.Settings.BATTERY_OFF -> offFiles()
                else -> if (intent != null) files(intent) else return
            }
            val root = File(dir, "power_supply")
            for ((supply, map) in files) {
                val d = File(root, supply)
                d.mkdirs()
                for ((name, value) in map) put(File(d, name), value)
            }
        }
    }

    /** What the guest's BatteryService should show; changes with the mode, the virtual battery or the phone's. */
    internal fun guestKey(settings: Library.Settings, intent: Intent?): String = when (settings.battery) {
        Library.Settings.BATTERY_SIMULATED ->
            "simulated:${simulatedCapacity(settings.batteryLevel, settings.batteryCharging)}:${settings.batteryCharging}"
        Library.Settings.BATTERY_OFF -> "off"
        else -> {
            val b = intent?.let { files(it)["battery"] }
            "host:${b?.get("capacity") ?: 100}:${b?.get("status") ?: "Unknown"}"
        }
    }

    /**
     * A simulated battery's charge. A battery that is not charging never
     * shows 0%: Android 13's BatteryService shuts a phone down when its
     * battery is present, at 0% and not charging (`shouldShutdownLocked`).
     */
    internal fun simulatedCapacity(level: Int, charging: Boolean): Int =
        if (charging) level.coerceIn(0, 100) else level.coerceIn(1, 100)

    /**
     * The shell commands that force the guest's BatteryService to [mode]'s
     * values, in the order they must run; empty when nothing can be told
     * (`host`, which only follows healthd, and `off` on Android 7.1 and older,
     * which cannot take the battery away).
     *
     * Every `set` runs BatteryService's checks at once. On Android 13
     * (`shouldShutdownLocked`: present, level 0, not charging -> shutdown)
     * the commands are ordered to never pass through that state: for a
     * present battery `level` and `status` go before `present 1`, and a
     * battery being removed goes `present 0` first. Before Android 8.0 the
     * check is `level == 0 && !powered`, so mains power goes first there.
     * The guest stays on mains power (`ac` 1, `usb` 0) in every mode, as its
     * files say: on battery its screen would turn off.
     */
    internal fun guestSetCommands(api: Int, mode: String, level: Int, charging: Boolean): List<String> {
        if (mode == Library.Settings.BATTERY_HOST) return emptyList()
        val modern = api >= API_CMD_BATTERY
        val prefix = if (modern) "cmd battery set " else "dumpsys battery set "
        if (mode == Library.Settings.BATTERY_OFF) {
            // `present` is only settable from Android 8.0.
            if (!modern) return emptyList()
            return listOf("present 0", "level 0", "status 1", "ac 1", "usb 0").map { prefix + it }
        }
        val charge = simulatedCapacity(level, charging)
        val status = if (charging) 2 else 4
        val keys = if (modern) {
            if (charge > 0) listOf("level $charge", "status $status", "present 1", "ac 1", "usb 0")
            else listOf("status $status", "level $charge", "present 1", "ac 1", "usb 0")
        } else {
            // No `present` before Android 8.0; mains power first so 0% is never unpowered.
            listOf("ac 1", "usb 0", "status $status", "level $charge")
        }
        return keys.map { prefix + it }
    }

    /** The shell command that lets the guest's BatteryService follow healthd again. */
    internal fun guestResetCommand(api: Int): String =
        if (api >= API_CMD_BATTERY) "cmd battery reset" else "dumpsys battery reset"

    /** The virtual battery: the chosen charge and charging state; the guest stays on mains power. */
    internal fun simulatedFiles(level: Int, charging: Boolean): Map<String, Map<String, String>> = mapOf(
        "ac" to mapOf("type" to "Mains", "online" to "1"),
        "usb" to mapOf("type" to "USB", "online" to "0"),
        "battery" to mapOf(
            "type" to "Battery", "present" to "1",
            "status" to if (charging) "Charging" else "Not charging",
            "health" to "Good", "capacity" to simulatedCapacity(level, charging).toString(),
            "technology" to "Li-ion", "voltage_now" to "3800000", "temp" to "250",
        ),
    )

    private fun simulatedFiles(settings: Library.Settings) = simulatedFiles(settings.batteryLevel, settings.batteryCharging)

    /** No battery: present 0, as a desktop with only mains power. */
    internal fun offFiles(): Map<String, Map<String, String>> = mapOf(
        "ac" to mapOf("type" to "Mains", "online" to "1"),
        "usb" to mapOf("type" to "USB", "online" to "0"),
        "battery" to mapOf(
            "type" to "Battery", "present" to "0",
            "status" to "Unknown", "health" to "Unknown", "capacity" to "0",
            "technology" to "Li-ion", "voltage_now" to "0", "temp" to "250",
        ),
    )

    /** The kernel's power supply files for the phone's state [intent]. */
    internal fun files(intent: Intent): Map<String, Map<String, String>> {
        val level = intent.getIntExtra(BatteryManager.EXTRA_LEVEL, -1)
        val scale = intent.getIntExtra(BatteryManager.EXTRA_SCALE, 100)
        val capacity = if (level >= 0 && scale > 0) (level * 100 / scale).coerceIn(0, 100) else 100
        // The guest is always on mains power (the phone powers it): its
        // screen then stays on like an emulator's (Settings' "stay awake
        // while plugged in", which the images set), where on battery it would
        // turn off after a minute and not wake on touch. A discharging
        // phone is a plugged-in battery that does not charge.
        val status = when (intent.getIntExtra(BatteryManager.EXTRA_STATUS, 0)) {
            BatteryManager.BATTERY_STATUS_CHARGING -> "Charging"
            BatteryManager.BATTERY_STATUS_FULL -> "Full"
            BatteryManager.BATTERY_STATUS_DISCHARGING,
            BatteryManager.BATTERY_STATUS_NOT_CHARGING -> "Not charging"
            else -> "Unknown"
        }
        val health = when (intent.getIntExtra(BatteryManager.EXTRA_HEALTH, 0)) {
            BatteryManager.BATTERY_HEALTH_GOOD -> "Good"
            BatteryManager.BATTERY_HEALTH_OVERHEAT -> "Overheat"
            BatteryManager.BATTERY_HEALTH_DEAD -> "Dead"
            BatteryManager.BATTERY_HEALTH_OVER_VOLTAGE -> "Over voltage"
            BatteryManager.BATTERY_HEALTH_COLD -> "Cold"
            BatteryManager.BATTERY_HEALTH_UNSPECIFIED_FAILURE -> "Unspecified failure"
            else -> "Unknown"
        }
        val voltage = intent.getIntExtra(BatteryManager.EXTRA_VOLTAGE, 0) // mV
        val temp = intent.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, 250) // 0.1 degree C
        val technology = intent.getStringExtra(BatteryManager.EXTRA_TECHNOLOGY)?.takeIf { it.isNotBlank() } ?: "Li-ion"
        return mapOf(
            "ac" to mapOf("type" to "Mains", "online" to "1"),
            "usb" to mapOf("type" to "USB", "online" to "0"),
            "battery" to mapOf(
                "type" to "Battery",
                "present" to if (intent.getBooleanExtra(BatteryManager.EXTRA_PRESENT, true)) "1" else "0",
                "status" to status,
                "health" to health,
                "capacity" to capacity.toString(),
                "technology" to technology,
                "voltage_now" to (voltage * 1000L).toString(),
                "temp" to temp.toString(),
            ),
        )
    }

    /** Replaces [f] whole, so the guest never reads half a value. */
    private fun put(f: File, value: String) {
        val text = value + "\n"
        try {
            if (f.exists() && f.readText() == text) return
            val tmp = File(f.parentFile, ".${f.name}.tmp")
            tmp.writeText(text)
            if (!tmp.renameTo(f)) throw IOException("rename to $f failed")
        } catch (e: IOException) {
            Log.w(TAG, "cannot write $f: $e")
        }
    }
}
