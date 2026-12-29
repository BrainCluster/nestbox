package org.nestbox.app

import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.widget.Toast
import java.io.File

/**
 * Says when an app the user installed in the virtual phone closes because
 * it does not fit the virtual phone's Android, so that it is not taken for
 * a Nestbox bug (docs/specs/apps-and-files.md section 1.3).
 *
 * The guest's `logcat -v time` for the runtime's crash reports
 * (`AndroidRuntime`) and Dalvik's class resolution (`dalvikvm`) is read
 * while it runs; [Parser] finds the crashes whose cause is plain from the
 * report. Everything else (native crashes above all, which may well be
 * Nestbox's) stays silent.
 */
object GuestCrashes {
    enum class Kind {
        /** Uses Android classes or methods the system does not have. */
        NEWER_ANDROID,

        /** Uses parts that Android had once and dropped (Apache HTTP). */
        REMOVED_FROM_ANDROID,

        /** Needs Google Play services, which Nestbox's systems do not have. */
        GOOGLE_SERVICES,
    }

    data class Crash(val process: String, val pid: Int, val kind: Kind, val missing: String?) {
        /** The package: a process is `package` or `package:name`. */
        val packageName: String get() = process.substringBefore(':')
    }

    /** The line the watcher's shell prints first: the guest's clock, which logcat's times use. */
    const val START_MARK = "NBSTART "

    /**
     * Reads `logcat -v time` lines one at a time; [line] answers a crash
     * once per crash report. Lines older than the [START_MARK] are skipped:
     * Android 4.4's logcat cannot start at the end of the log.
     */
    class Parser {
        private var since: String? = null

        /** Per pid: Android classes Dalvik could not resolve, last first. */
        private val unresolved = LinkedHashMap<Int, MutableList<String>>()

        /**
         * Per pid: what Dalvik lacked when it rejected a class ("Verifier
         * rejected class"). Later lines do not count: the crash handler
         * loads more code that fails to resolve (Glow Hockey's Google
         * library: `dalvik.system.DelegateLastClassLoader`).
         */
        private val rejected = HashMap<Int, List<String>>()

        /** Per pid: the process of the crash report being read; null once answered. */
        private val reports = HashMap<Int, String?>()

        fun line(raw: String): Crash? {
            if (raw.startsWith(START_MARK)) {
                since = raw.removePrefix(START_MARK).trim()
                return null
            }
            val m = LINE.matchEntire(raw.trimEnd()) ?: return null
            val (time, _, tag, pidText, msg) = m.destructured
            if (since?.let { time < it } == true) return null
            val pid = pidText.toInt()
            when (tag.trim()) {
                "dalvikvm" -> {
                    if (msg.startsWith("Verifier rejected class") && pid !in rejected) {
                        rejected[pid] = unresolved[pid].orEmpty().toList()
                    }
                    dalvikMissing(msg)?.let { name ->
                        unresolved.getOrPut(pid) { mutableListOf() }.add(0, name)
                        while (unresolved.size > 32) unresolved.remove(unresolved.keys.first())
                    }
                    return null
                }
                "AndroidRuntime" -> {}
                else -> return null
            }
            if (msg.startsWith("FATAL EXCEPTION")) {
                reports[pid] = ""
                return null
            }
            if (pid !in reports) return null
            if (msg.startsWith("Process: ")) {
                if (reports[pid] != null) reports[pid] = msg.removePrefix("Process: ").substringBefore(',').trim()
                return null
            }
            val process = reports[pid]?.takeIf { it.isNotEmpty() } ?: return null
            val (kind, missing) = classify(msg, rejected[pid] ?: unresolved[pid].orEmpty()) ?: return null
            reports[pid] = null
            rejected.remove(pid)
            return Crash(process, pid, kind, missing)
        }
    }

    /** `12-18 17:05:35.517 E/AndroidRuntime(10366): text` */
    private val LINE = Regex("""^(\d\d-\d\d \d\d:\d\d:\d\d)\.\d+ ([VDIWEF])/([^(]+)\(\s*(\d+)\): ?(.*)$""")

    private val MISSING_TYPES = setOf(
        "NoSuchMethodError", "NoSuchFieldError", "NoClassDefFoundError", "ClassNotFoundException", "VerifyError",
    )

    private val PLATFORM = listOf("android.", "java.", "javax.", "dalvik.")

    /** The Android class Dalvik could not resolve in [msg], if any. */
    fun dalvikMissing(msg: String): String? {
        // Failed resolving Lcom/x/f$a; interface 600 'Landroid/view/PixelCopy$OnPixelCopyFinishedListener;'
        Regex("""Failed resolving .*'L([\w/$]+);'""").find(msg)?.let { return dotted(it.groupValues[1]) }
        // Could not find class 'android.x.Y', referenced from method ...
        Regex("""Could not find class '([\w.$]+)'""").find(msg)?.let { return it.groupValues[1] }
        return null
    }

    private fun dotted(s: String) = s.replace('/', '.')

    /** One line of a crash report: the kind of crash and what was missing, if it is one we explain. */
    fun classify(msg: String, unresolved: List<String>): Pair<Kind, String?>? {
        if ("GooglePlayServicesNotAvailableException" in msg || "GooglePlayServicesRepairableException" in msg ||
            "Google Play services is missing" in msg || "Google Play Store is missing" in msg
        ) {
            return Kind.GOOGLE_SERVICES to null
        }
        val m = Regex("""java\.lang\.(\w+)(?::\s*(.*))?""").find(msg) ?: return null
        val type = m.groupValues[1]
        if (type !in MISSING_TYPES) return null
        val text = m.groupValues[2]
        val named = missingName(text)
        if (type == "VerifyError") {
            // Dalvik names the app's class only; what it lacked came before.
            val name = unresolved.firstOrNull { n -> PLATFORM.any { n.startsWith(it) } || n.startsWith(GMS) }
                ?: return null
            return kindOf(name)?.let { it to name.substringBefore('$') }
        }
        named ?: return null
        return kindOf(named)?.let { it to named.substringBefore('$') }
    }

    private const val GMS = "com.google.android.gms"

    private fun kindOf(name: String): Kind? = when {
        name.startsWith(GMS) || name.startsWith("com.google.android.play.core") -> Kind.GOOGLE_SERVICES
        name.startsWith("org.apache.http.") -> Kind.REMOVED_FROM_ANDROID
        PLATFORM.any { name.startsWith(it) } -> Kind.NEWER_ANDROID
        else -> null
    }

    /** The class (or class.member) an exception's message says is missing. */
    fun missingName(text: String): String? {
        // ART: No virtual method getActiveNetwork()Landroid/net/Network; in class Landroid/net/ConnectivityManager; ...
        Regex("""^No (?:\w+ )?(?:method|field) (\w+).* in class L([\w/$]+);""").find(text)?.let {
            return dotted(it.groupValues[2]) + "." + it.groupValues[1]
        }
        // ART: Failed resolution of: Landroid/view/PixelCopy;
        Regex("""Failed resolution of: L([\w/$]+);""").find(text)?.let { return dotted(it.groupValues[1]) }
        // Didn't find class "android.view.PixelCopy" on path: ...
        Regex("""Didn't find class "([\w.$]+)"""").find(text)?.let { return it.groupValues[1] }
        // Dalvik: android.net.ConnectivityManager.getActiveNetwork, or a plain (slashed) class name.
        val word = text.trim().substringBefore(' ').removePrefix("L").removeSuffix(";")
        return if (Regex("""[\w/$.]+""").matches(word) && ('.' in word || '/' in word)) dotted(word) else null
    }

    /** The two lines a toast may show (Android 12 and newer cut the rest). */
    fun toastText(kind: Kind, label: String, api: Int): UiText {
        val v = Library.androidVersion(api)
        return when (kind) {
            Kind.NEWER_ANDROID ->
                if (v != null) UiText(R.string.crash_toast_newer, listOf(label, v))
                else UiText(R.string.crash_toast_newer_unknown, listOf(label))
            Kind.REMOVED_FROM_ANDROID ->
                if (v != null) UiText(R.string.crash_toast_older, listOf(label, v))
                else UiText(R.string.crash_toast_older_unknown, listOf(label))
            Kind.GOOGLE_SERVICES -> UiText(R.string.crash_toast_google, listOf(label))
        }
    }

    /** The notification's text: what was missing, and where the app would run. */
    fun details(kind: Kind, label: String, api: Int, missing: String?): UiText {
        val system = ApkCheck.systemName(api)
        return when (kind) {
            Kind.NEWER_ANDROID ->
                if (missing != null) UiText(R.string.crash_detail_newer_missing, listOf(label, missing, system))
                else UiText(R.string.crash_detail_newer_parts, listOf(label, system))
            Kind.REMOVED_FROM_ANDROID ->
                if (missing != null) UiText(R.string.crash_detail_removed_missing, listOf(label, missing, system))
                else UiText(R.string.crash_detail_removed_parts, listOf(label, system))
            Kind.GOOGLE_SERVICES -> UiText(R.string.crash_detail_google, listOf(label))
        }
    }

    // ---- The watcher, in VmService's process.

    /**
     * Reads the running guest's log until [stop] or the guest's end. Blocks:
     * a thread of its own. [alive] says whether to go on after logcat ends
     * (it does when the guest's framework restarts).
     */
    fun watch(context: Context, containerId: String, alive: () -> Boolean, started: (Process) -> Unit) {
        val dir = Vm.containerDir(context, containerId)
        val shown = HashMap<String, Long>()
        while (alive()) {
            val p = try {
                GuestShell.builder(
                    context,
                    listOf(
                        "run", dir.absolutePath, "--", "/system/bin/sh", "-c",
                        "echo $START_MARK$(date '+%m-%d %H:%M:%S'); " +
                            "exec logcat -v time AndroidRuntime:E dalvikvm:I '*:S'",
                    ),
                ).redirectErrorStream(true).start()
            } catch (e: Exception) {
                Log.w(Vm.TAG, "crash watcher: cannot start logcat: $e")
                return
            }
            started(p)
            val parser = Parser()
            try {
                p.inputStream.bufferedReader().useLines { lines ->
                    for (l in lines) {
                        val c = parser.line(l) ?: continue
                        val now = System.currentTimeMillis()
                        // One message per app and minute: some apps crash in a loop.
                        if ((shown[c.packageName] ?: 0L) > now - 60_000) continue
                        shown[c.packageName] = now
                        report(context, containerId, c)
                    }
                }
            } catch (_: Exception) {
            }
            p.destroy()
            if (alive()) Thread.sleep(5_000)
        }
    }

    private fun report(context: Context, containerId: String, c: Crash) {
        val dir = Vm.containerDir(context, containerId)
        // Apps the user installed only: a built-in app's crash may be Nestbox's.
        val apk = installedApk(File(dir, "root/data/app"), c.packageName) ?: return
        val api = Library.containerApi(dir)
        val pm = context.packageManager
        val info = pm.getPackageArchiveInfo(apk.path, 0)
        val ai = info?.applicationInfo?.apply {
            sourceDir = apk.path
            publicSourceDir = apk.path
        }
        val label = ai?.loadLabel(pm)?.toString() ?: c.packageName
        val hint = if (c.kind == Kind.NEWER_ANDROID && ai != null) {
            // Where it would go, on a newer Android than this one.
            val zip = ApkCheck.archive(apk)
            val app = ApkCheck.App(label, maxOf(ai.minSdkVersion, api + 1), ai.targetSdkVersion, zip.nativeAbis, zip.v1Signed)
            ApkInstaller.whereElse(context, app, containerId)
        } else {
            null
        }
        Log.i(Vm.TAG, "guest app ${c.process} closed: ${c.kind} ${c.missing ?: ""}")
        val toast = toastText(c.kind, label, api)
        val detail = details(c.kind, label, api, c.missing)
        val toastText = context.getString(toast)
        val text = context.getString(detail) + (hint?.let { "\n\n$it" } ?: "")
        Handler(Looper.getMainLooper()).post {
            Toast.makeText(context, toastText, Toast.LENGTH_LONG).show()
            notify(context, containerId, c.packageName, context.getString(R.string.crash_title, label), text)
        }
    }

    /** The APK of [pkg] under the guest's /data/app, in any Android's layout. */
    fun installedApk(appDir: File, pkg: String): File? {
        // 4.4: pkg-1.apk. 5 to 7: pkg-1/base.apk. 8 to 10: pkg-<hash>/base.apk.
        // 11 and newer: ~~<hash>/pkg-<hash>/base.apk.
        val top = appDir.listFiles() ?: return null
        val dirs = top.filter { it.isDirectory && it.name.startsWith("~~") }.flatMap { (it.listFiles() ?: emptyArray()).toList() } +
            top.toList()
        for (f in dirs) {
            if (!f.name.startsWith("$pkg-")) continue
            if (f.isFile && f.name.endsWith(".apk")) return f
            File(f, "base.apk").takeIf { it.isFile }?.let { return it }
        }
        return null
    }

    private const val CHANNEL = "nb-vm"

    private fun notify(context: Context, containerId: String, pkg: String, title: String, text: String) {
        val open = PendingIntent.getActivity(
            context, 0, DisplayActivity.intent(context, containerId), PendingIntent.FLAG_IMMUTABLE,
        )
        val n = Notification.Builder(context, CHANNEL)
            .setSmallIcon(android.R.drawable.stat_notify_error)
            .setContentTitle(title)
            .setContentText(text.substringBefore("\n"))
            .setStyle(Notification.BigTextStyle().bigText(text))
            .setContentIntent(open)
            .setAutoCancel(true)
            .build()
        context.getSystemService(NotificationManager::class.java).notify(1000 + ("$containerId/$pkg".hashCode() and 0xfff), n)
    }
}
