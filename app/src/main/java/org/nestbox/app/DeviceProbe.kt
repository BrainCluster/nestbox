package org.nestbox.app

import android.content.Context
import android.os.Build
import android.os.PowerManager
import android.os.StatFs
import android.provider.Settings
import android.system.Os
import android.system.OsConstants

/**
 * Card K6: reads the facts [DeviceChecks] judges, with the app's own
 * rights. The phantom-process settings usually need more
 * ([PrivilegedShell]); what was read that way last is remembered, so the
 * check does not fall back to "unknown" on every visit.
 */
object DeviceProbe {
    private const val PREFS = "device-checks"

    fun facts(context: Context): DeviceChecks.Facts = DeviceChecks.Facts(
        abis = Build.SUPPORTED_ABIS.toList(),
        pageSize = Os.sysconf(OsConstants._SC_PAGESIZE),
        freeBytes = StatFs(context.filesDir.path).availableBytes,
        sdk = Build.VERSION.SDK_INT,
        phantom = phantom(context),
        batteryExempt = context.getSystemService(PowerManager::class.java)
            .isIgnoringBatteryOptimizations(context.packageName),
    )

    /** With the app's rights, else the last privileged read, else unknown. */
    fun phantom(context: Context): DeviceChecks.Phantom =
        unprivileged(context) ?: remembered(context) ?: DeviceChecks.Phantom(read = false)

    private fun unprivileged(context: Context): DeviceChecks.Phantom? {
        // Android 17 (LineageOS 24) lets apps read this; older releases may
        // need READ_DEVICE_CONFIG, which apps do not get. Nothing is no
        // answer: unset and hidden look the same from here.
        val limit = try {
            val dc = Class.forName("android.provider.DeviceConfig")
            dc.getMethod("getProperty", String::class.java, String::class.java)
                .invoke(null, "activity_manager", "max_phantom_processes") as String?
        } catch (_: Throwable) {
            null
        } ?: return null
        val monitor = try {
            Settings.Global.getString(context.contentResolver, "settings_enable_monitor_phantom_procs")
        } catch (_: Throwable) {
            null
        }
        return DeviceChecks.Phantom(read = true, limit = limit?.toIntOrNull(), monitorDisabled = monitor == "false")
    }

    private fun remembered(context: Context): DeviceChecks.Phantom? {
        val p = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        if (!p.getBoolean("phantomRead", false)) return null
        return DeviceChecks.Phantom(
            read = true,
            limit = p.getInt("phantomLimit", -1).takeIf { it >= 0 },
            monitorDisabled = p.getBoolean("phantomMonitorDisabled", false),
        )
    }

    /** Reads the settings through [shell] and remembers them. */
    fun readPrivileged(context: Context, shell: PrivilegedShell): DeviceChecks.Phantom {
        val r = shell.run(DeviceChecks.PHANTOM_READ)
        val phantom = if (r.exit == 0) DeviceChecks.parsePhantom(r.output) else DeviceChecks.Phantom(read = false)
        if (phantom.read) {
            context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
                .putBoolean("phantomRead", true)
                .putInt("phantomLimit", phantom.limit ?: -1)
                .putBoolean("phantomMonitorDisabled", phantom.monitorDisabled == true)
                .apply()
        }
        return phantom
    }

    /** The user has seen the phone check once (it opens by itself on first start). */
    fun seen(context: Context) = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getBoolean("seen", false)

    fun markSeen(context: Context) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putBoolean("seen", true).apply()
    }
}
