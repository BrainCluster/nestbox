package org.nestbox.app

import android.content.Context
import android.os.Build
import java.io.File
import java.io.OutputStream
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.concurrent.TimeUnit
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

/**
 * Card K7: a virtual phone's logs in one zip, for a bug report
 * (docs/specs/settings-logs.md section 3).
 *
 * - `info.txt`: app, phone and container facts, the phone check.
 * - `log/<name>`: the container's `log/` directory: the supervisor's output,
 *   the guest kernel log (`kmsg.log`), `netd.log`.
 * - `guest-logcat.txt`: the guest's `logcat -b all`, when it runs.
 * - `app-logcat.txt`: the app's own log lines (Android shows an app only
 *   its own).
 */
object LogExport {
    const val INFO = "info.txt"
    const val GUEST_LOGCAT = "guest-logcat.txt"
    const val APP_LOGCAT = "app-logcat.txt"

    fun fileName(containerId: String, now: Date = Date()): String =
        "nestbox-logs-$containerId-" + SimpleDateFormat("yyyyMMdd-HHmmss", Locale.ROOT).format(now) + ".zip"

    /** Writes the zip to [out] and closes it. Blocks; off the main thread. Returns the entry names. */
    fun write(context: Context, containerId: String, out: OutputStream): List<String> {
        val dir = Vm.containerDir(context, containerId)
        val names = ArrayList<String>()
        val running = Vm.isRunning(context, containerId)
        ZipOutputStream(out.buffered()).use { zip ->
            fun put(name: String, bytes: ByteArray) {
                zip.putNextEntry(ZipEntry(name))
                zip.write(bytes)
                zip.closeEntry()
                names += name
            }
            put(INFO, info(context, containerId, dir, running).toByteArray())
            (File(dir, "log").listFiles() ?: emptyArray()).filter { it.isFile }.sortedBy { it.name }.forEach { f ->
                zip.putNextEntry(ZipEntry("log/${f.name}"))
                f.inputStream().use { it.copyTo(zip) }
                zip.closeEntry()
                names += "log/${f.name}"
            }
            if (running) {
                // `-b all` came with Android 5.0; older logcat takes the buffers one by one.
                val buffers = if (Library.containerApi(dir) in 1..20) {
                    listOf("-b", "main", "-b", "system", "-b", "radio", "-b", "events")
                } else {
                    listOf("-b", "all")
                }
                val r = GuestShell.run(
                    context, listOf("/system/bin/logcat", "-d") + buffers + listOf("-v", "threadtime"), 60, containerId,
                )
                put(GUEST_LOGCAT, (r.output + if (r.exitCode != 0) "\n(logcat exited with ${r.exitCode})\n" else "").toByteArray())
            }
            put(APP_LOGCAT, appLogcat().toByteArray())
        }
        return names
    }

    private fun info(context: Context, id: String, dir: File, running: Boolean): String = buildString {
        val pi = context.packageManager.getPackageInfo(context.packageName, 0)
        appendLine("Nestbox ${pi.versionName} (${pi.longVersionCode})")
        appendLine("Exported: ${Date()}")
        appendLine("Phone: ${Build.MANUFACTURER} ${Build.MODEL}, Android ${Build.VERSION.RELEASE} (API ${Build.VERSION.SDK_INT})")
        appendLine("ABIs: ${Build.SUPPORTED_ABIS.joinToString(", ")}")
        appendLine("Kernel: ${System.getProperty("os.version")}")
        appendLine()
        appendLine("Container: $id, ${if (running) "running" else "stopped"}")
        val json = File(dir, "container.json")
        appendLine(if (json.exists()) json.readText() else "(no container.json)")
        appendLine("Phone check:")
        try {
            for (c in DeviceChecks.evaluate(DeviceProbe.facts(context))) {
                appendLine(
                    "  ${c.id} ${c.state}: " +
                        context.getString(c.detailRes, *c.detailArgs.toTypedArray()),
                )
            }
        } catch (e: Exception) {
            appendLine("  failed: $e")
        }
    }

    private fun appLogcat(): String = try {
        val p = ProcessBuilder("logcat", "-d", "-v", "threadtime").redirectErrorStream(true).start()
        val text = p.inputStream.bufferedReader().readText()
        p.waitFor(10, TimeUnit.SECONDS)
        text
    } catch (e: Exception) {
        "(logcat failed: $e)\n"
    }
}
