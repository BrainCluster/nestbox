package org.nestbox.app

import android.content.Context
import android.content.pm.ApplicationInfo
import android.net.Uri
import android.util.Log
import java.io.File

/**
 * Installs an APK from the phone into the running guest (card X2): copies
 * it into the container and runs the guest's own `pm install`.
 */
object ApkInstaller {
    sealed class Outcome {
        data class Installed(val label: String, val packageName: String) : Outcome()
        data class Failed(val reason: String) : Outcome()
    }

    /** Where the APK waits for `pm`, as the guest sees it. */
    private const val GUEST_TMP = "/data/local/tmp"

    /** Blocks for as long as the installation takes: call it off the main thread. */
    fun install(context: Context, uri: Uri, containerId: String? = null): Outcome =
        tryInstall(context, uri, containerId).also {
            if (it is Outcome.Failed) Log.i(Vm.TAG, "install failed: " + it.reason.replace("\n\n", " "))
        }

    /**
     * Installs an app that is already on this phone ([packageName]) into the
     * running guest ([containerId], or the first virtual phone that runs).
     * Its base APK and every split APK are copied and installed together in
     * one package-manager session, so split apps go in whole. Blocks for as
     * long as the installation takes: call it off the main thread.
     */
    fun installPhoneApp(context: Context, packageName: String, containerId: String? = null): Outcome =
        tryInstallPhoneApp(context, packageName, containerId).also {
            if (it is Outcome.Failed) Log.i(Vm.TAG, "phone app install failed: " + it.reason.replace("\n\n", " "))
        }

    /** Into [containerId], or the first virtual phone that runs. */
    private fun tryInstall(context: Context, uri: Uri, containerId: String?): Outcome {
        val id = containerId?.takeIf { Vm.isRunning(context, it) } ?: if (containerId != null) {
            return Outcome.Failed(context.getString(R.string.install_phone_guest_not_running))
        } else {
            Vm.runningContainer(context) ?: return Outcome.Failed(context.getString(R.string.install_phone_no_guest))
        }
        val tmpDir = File(Vm.containerDir(context, id), "root$GUEST_TMP")
        if (!tmpDir.isDirectory && !tmpDir.mkdirs()) {
            return Outcome.Failed(context.getString(R.string.install_file_put_failed))
        }
        val name = "nestbox-install-${System.currentTimeMillis()}.apk"
        val apk = File(tmpDir, name)
        try {
            try {
                val input = context.contentResolver.openInputStream(uri)
                    ?: return Outcome.Failed(context.getString(R.string.install_file_open_failed))
                input.use { src -> apk.outputStream().use { src.copyTo(it) } }
            } catch (e: Exception) {
                val full = e.message?.contains("ENOSPC") == true || e.message?.contains("No space") == true
                return Outcome.Failed(
                    if (full) context.getString(R.string.install_phone_storage_full)
                    else context.getString(R.string.install_file_read_failed, e.message),
                )
            }
            // Readable by every guest uid: pm runs as root, but the guest's
            // package manager (uid system) opens the file as well.
            apk.setReadable(true, false)

            // Name it and check it before installing, from the phone's own
            // parser and the zip's entries (ApkCheck).
            val pm = context.packageManager
            val info = pm.getPackageArchiveInfo(apk.path, 0)
                ?: run {
                    val notApp = ApkCheck.notAnApp(ApkCheck.archive(apk))
                    return Outcome.Failed(context.getString(notApp))
                }
            val ai = info.applicationInfo
            ai?.let {
                it.sourceDir = apk.path
                it.publicSourceDir = apk.path
            }
            val label = ai?.loadLabel(pm)?.toString() ?: info.packageName
            val zip = ApkCheck.archive(apk)
            val app = ApkCheck.App(
                label = label,
                minSdk = ai?.minSdkVersion ?: 0,
                targetSdk = ai?.targetSdkVersion ?: 0,
                nativeAbis = zip.nativeAbis,
                v1Signed = zip.v1Signed,
            )
            val sys = ApkCheck.system(Vm.containerDir(context, id))
            ApkCheck.problem(app, sys)?.let { p ->
                val problem = context.getString(p)
                return Outcome.Failed(whereElse(context, app, id)?.let { "$problem\n\n$it" } ?: problem)
            }

            // pm is a shell script; the loader starts native programs only.
            val testOnly = ai != null && (ai.flags and ApplicationInfo.FLAG_TEST_ONLY) != 0
            val r = installSingle(context, id, name, testOnly, info.packageName)
            return if (ApkCheck.pmSucceeded(r.output)) {
                Outcome.Installed(label, info.packageName)
            } else {
                val failure = ApkCheck.pmFailure(r.output, app, sys)
                Outcome.Failed(context.getString(failure))
            }
        } finally {
            apk.delete()
        }
    }

    /** `pm install` of one APK already staged at [GUEST_TMP]/[name]; retries without -f if pm rejects it. */
    private fun installSingle(
        context: Context, id: String, name: String, testOnly: Boolean, packageName: String,
    ): GuestShell.Result {
        fun pmInstall(internal: Boolean): GuestShell.Result {
            val r = GuestShell.run(
                context,
                listOf("/system/bin/sh", "/system/bin/pm", "install") + ApkCheck.pmFlags(testOnly, internal) +
                    "$GUEST_TMP/$name",
                300,
                id,
            )
            Log.i(Vm.TAG, "pm install $packageName: exit ${r.exitCode}: ${r.output.trim()}")
            return r
        }
        // A pm that does not know -f (none seen) gets a second try without it.
        return pmInstall(internal = true).let { if (ApkCheck.unknownOption(it.output)) pmInstall(internal = false) else it }
    }

    /**
     * Installs a staged base APK and its split APKs in one session:
     * `pm install-create`, one `pm install-write` per APK, `pm install-commit`.
     * On a failed write the session is abandoned. The final result is the
     * commit's (or the first failure's) output, for [ApkCheck.pmSucceeded].
     */
    private fun installSession(
        context: Context, id: String, staged: List<Pair<File, String>>, testOnly: Boolean, packageName: String,
    ): GuestShell.Result {
        fun pm(vararg args: String, timeout: Long = 300): GuestShell.Result =
            GuestShell.run(context, listOf("/system/bin/sh", "/system/bin/pm") + args, timeout, id)
        fun create(internal: Boolean): GuestShell.Result =
            pm("install-create", *ApkCheck.pmFlags(testOnly, internal).toTypedArray())
        var created = create(internal = true)
        if (ApkCheck.unknownOption(created.output)) created = create(internal = false)
        Log.i(Vm.TAG, "pm install-create $packageName: exit ${created.exitCode}: ${created.output.trim()}")
        val session = Regex("""\[(\d+)]""").find(created.output)?.groupValues?.get(1) ?: return created
        for ((i, item) in staged.withIndex()) {
            val (file, name) = item
            val r = pm("install-write", "-S", file.length().toString(), session, "apk-$i", "$GUEST_TMP/$name")
            Log.i(Vm.TAG, "pm install-write $packageName apk-$i: exit ${r.exitCode}: ${r.output.trim()}")
            // install-write prints "Success" (possibly after SELinux noise); a Failure is an error.
            val wrote = r.output.contains("Success") && !r.output.contains("Failure [")
            if (!wrote) {
                pm("install-abandon", session, timeout = 60)
                return r
            }
        }
        val committed = pm("install-commit", session)
        Log.i(Vm.TAG, "pm install-commit $packageName: exit ${committed.exitCode}: ${committed.output.trim()}")
        return committed
    }

    /** Copies [packageName]'s base and split APKs into [id] and installs them there. */
    private fun tryInstallPhoneApp(context: Context, packageName: String, containerId: String?): Outcome {
        val id = containerId?.takeIf { Vm.isRunning(context, it) } ?: if (containerId != null) {
            return Outcome.Failed(context.getString(R.string.install_phone_guest_not_running))
        } else {
            Vm.runningContainer(context) ?: return Outcome.Failed(context.getString(R.string.install_phone_no_guest))
        }
        val pm = context.packageManager
        val ai = try {
            pm.getApplicationInfo(packageName, 0)
        } catch (_: Exception) {
            return Outcome.Failed(context.getString(R.string.install_phone_not_found, packageName))
        }
        val sources = (listOfNotNull(ai.sourceDir) + (ai.splitSourceDirs?.toList() ?: emptyList()))
            .distinct().map { File(it) }
        if (sources.isEmpty() || sources.any { !it.isFile }) {
            return Outcome.Failed(context.getString(R.string.install_phone_no_files))
        }
        val tmpDir = File(Vm.containerDir(context, id), "root$GUEST_TMP")
        if (!tmpDir.isDirectory && !tmpDir.mkdirs()) return Outcome.Failed(context.getString(R.string.install_phone_no_files))
        val stamp = System.currentTimeMillis()
        val staged = ArrayList<Pair<File, String>>()
        try {
            for ((i, src) in sources.withIndex()) {
                val name = "nestbox-phone-$stamp-$i.apk"
                val dst = File(tmpDir, name)
                try {
                    src.inputStream().use { input -> dst.outputStream().use { input.copyTo(it) } }
                } catch (e: Exception) {
                    dst.delete()
                    return Outcome.Failed(context.getString(R.string.install_phone_read_failed, e.message.orEmpty()))
                }
                // Readable by every guest uid (as in tryInstall).
                dst.setReadable(true, false)
                staged += dst to name
            }
            val base = staged.first().first
            val info = pm.getPackageArchiveInfo(base.path, 0)
                ?: run {
                    val notApp = ApkCheck.notAnApp(ApkCheck.archive(base))
                    return Outcome.Failed(context.getString(notApp))
                }
            val parsed = info.applicationInfo
            parsed?.let {
                it.sourceDir = base.path
                it.publicSourceDir = base.path
            }
            val label = parsed?.loadLabel(pm)?.toString() ?: info.packageName
            val zip = ApkCheck.archive(base)
            val app = ApkCheck.App(
                label = label,
                minSdk = parsed?.minSdkVersion ?: 0,
                targetSdk = parsed?.targetSdkVersion ?: 0,
                nativeAbis = zip.nativeAbis,
                v1Signed = zip.v1Signed,
            )
            val sys = ApkCheck.system(Vm.containerDir(context, id))
            ApkCheck.problem(app, sys)?.let { p ->
                val problem = context.getString(p)
                return Outcome.Failed(whereElse(context, app, id)?.let { "$problem\n\n$it" } ?: problem)
            }
            val testOnly = parsed != null && (parsed.flags and ApplicationInfo.FLAG_TEST_ONLY) != 0
            val r = if (staged.size == 1) {
                installSingle(context, id, staged[0].second, testOnly, info.packageName)
            } else {
                installSession(context, id, staged, testOnly, info.packageName)
            }
            return if (ApkCheck.pmSucceeded(r.output)) {
                Outcome.Installed(label, info.packageName)
            } else {
                val failure = ApkCheck.pmFailure(r.output, app, sys)
                Outcome.Failed(context.getString(failure))
            }
        } finally {
            for ((file, _) in staged) file.delete()
        }
    }

    /** Where [app] would go instead of the virtual phone [running], if anywhere ([ApkCheck.hint]). */
    fun whereElse(context: Context, app: ApkCheck.App, running: String): String? {
        val phones = Library.containers(context.filesDir).filter { it.id != running }
            .map { it.name to ApkCheck.system(Vm.containerDir(context, it.id)) }
        val roms = Library.roms(context.filesDir)
        val have = roms.map { it.androidApi }.toSet()
        val hint = ApkCheck.hint(
            app,
            phones,
            roms.map { ApkCheck.system(it) },
            RomCatalog.entries.filter { it.androidApi !in have }.map { ApkCheck.system(it) },
        ) ?: return null
        return context.getString(hint)
    }
}
