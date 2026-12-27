package org.nestbox.app

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.BatteryManager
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
 * phone's battery, and `off` means the guest has no battery. A change reaches
 * a running guest: the files are rewritten and the guest's BatteryService is
 * told with `cmd battery`, because healthd alone reads the files only on its
 * own schedule.
 */
object BatterySync {
    private const val TAG = "NestboxBattery"

    private var receiver: BroadcastReceiver? = null

    /** The last host battery broadcast; also the value used while the mode is host. */
    @Volatile private var lastIntent: Intent? = null

    /** The context and container of the polling thread that follows the setting. */
    @Volatile private var poller: Thread? = null
    @Volatile private var polling = false
    @Volatile private var appContext: Context? = null
    @Volatile private var containerDir: File? = null

    /** What the guest's BatteryService was last told, so it is told only on a change. */
    @Volatile private var lastGuestKey: String? = null

    /** Writes the current values, then follows changes. Main thread. */
    fun connect(context: Context, containerDir: File) {
        disconnect(context)
        val dir = File(containerDir, "power_supply")
        val r = object : BroadcastReceiver() {
            override fun onReceive(c: Context, intent: Intent) {
                lastIntent = intent
                write(dir, containerDir, intent)
            }
        }
        // The broadcast is sticky: the current state comes back at once.
        val now = context.applicationContext.registerReceiver(r, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
        receiver = r
        lastIntent = now
        if (now != null) write(dir, containerDir, now) else write(dir, containerDir, null)
        appContext = context.applicationContext
        this.containerDir = containerDir
        // Do not poke the guest at once: before it has booted there is no
        // BatteryService yet, and its healthd reads the files above.
        lastGuestKey = guestKey(Library.settings(containerDir), now)
        polling = true
        poller = Thread({
            while (polling) {
                try {
                    Thread.sleep(2_000)
                } catch (_: InterruptedException) {
                    break
                }
                if (!polling) break
                val ctx = appContext ?: break
                val cdir = this.containerDir ?: break
                write(dir, cdir, lastIntent)
                val settings = Library.settings(cdir)
                val key = guestKey(settings, lastIntent)
                if (key != lastGuestKey && pokeGuest(ctx, cdir, settings, lastIntent)) lastGuestKey = key
            }
        }, "nb-battery").apply { isDaemon = true; start() }
    }

    /** Main thread. The files keep the last values. */
    fun disconnect(context: Context) {
        polling = false
        poller?.interrupt()
        poller = null
        appContext = null
        containerDir = null
        lastIntent = null
        lastGuestKey = null
        val r = receiver ?: return
        receiver = null
        try {
            context.applicationContext.unregisterReceiver(r)
        } catch (_: IllegalArgumentException) {
        }
    }

    /** The power supply files for [settings], reading the phone only in host mode. */
    @Synchronized
    private fun write(dir: File, containerDir: File, intent: Intent?) {
        val settings = Library.settings(containerDir)
        val files = when (settings.battery) {
            Library.Settings.BATTERY_SIMULATED -> simulatedFiles(settings)
            Library.Settings.BATTERY_OFF -> offFiles()
            else -> if (intent != null) files(intent) else return
        }
        for ((supply, map) in files) {
            val d = File(dir, supply)
            d.mkdirs()
            for ((name, value) in map) put(File(d, name), value)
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
     * shows 0%: Android's BatteryService shuts a phone down when its battery
     * is present, at 0% and not charging (`shouldShutdownLocked`).
     */
    internal fun simulatedCapacity(level: Int, charging: Boolean): Int =
        if (charging) level.coerceIn(0, 100) else level.coerceIn(1, 100)

    /**
     * Tells the running guest's BatteryService with `cmd battery set`; sysfs
     * alone is read by healthd on its own schedule. Every `cmd battery set`
     * runs BatteryService's checks at once, so the commands are ordered to
     * never pass through a state Android takes for a dead battery (present,
     * 0%, not charging: `shutdown,battery`). The guest stays on mains power
     * (`ac` 1) in every mode, as its files say: on battery its screen would
     * turn off.
     */
    private fun pokeGuest(context: Context, containerDir: File, settings: Library.Settings, intent: Intent?): Boolean {
        val cmds = ArrayList<String>()
        val present: Int
        val level: Int
        val status: Int
        when (settings.battery) {
            Library.Settings.BATTERY_SIMULATED -> {
                present = 1
                level = simulatedCapacity(settings.batteryLevel, settings.batteryCharging)
                // As the files say: a plugged-in battery that charges or does not charge.
                status = if (settings.batteryCharging) 2 else 4
            }
            Library.Settings.BATTERY_OFF -> {
                present = 0
                level = 0
                status = 1
            }
            else -> {
                if (intent == null) return false
                val b = files(intent)["battery"]!!
                present = 1
                level = b["capacity"]?.toIntOrNull() ?: 100
                status = when (b["status"]) {
                    "Charging" -> 2
                    "Full" -> 5
                    "Not charging" -> 4
                    else -> 1
                }
            }
        }
        if (present == 0) {
            // No battery: take it away first, so the rest cannot look like a dead one.
            cmds += "present 0"; cmds += "level $level"; cmds += "status $status"
        } else if (level > 0) {
            // A real charge first (no shutdown at a level above 0), then the status, and present last.
            cmds += "level $level"; cmds += "status $status"; cmds += "present 1"
        } else {
            // 0% charging: charging first, then the level, present last.
            cmds += "status $status"; cmds += "level $level"; cmds += "present 1"
        }
        cmds += "ac 1"; cmds += "usb 0"
        val cmd = cmds.joinToString("; ") { "cmd battery set $it" }
        val r = GuestShell.run(context, listOf("/system/bin/sh", "-c", cmd), 15, containerDir.name)
        Log.i(TAG, "battery ${settings.battery}: cmd battery exit ${r.exitCode}")
        return r.exitCode == 0
    }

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
