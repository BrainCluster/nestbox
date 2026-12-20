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

    /** Into [containerId], or the first virtual phone that runs. */
    private fun tryInstall(context: Context, uri: Uri, containerId: String?): Outcome {
        val id = containerId?.takeIf { Vm.isRunning(context, it) } ?: if (containerId != null) {
            return Outcome.Failed("The virtual phone is not running. Start it first.")
        } else {
            Vm.runningContainer(context) ?: return Outcome.Failed("No virtual phone is running. Start one first.")
        }
        val tmpDir = File(Vm.containerDir(context, id), "root$GUEST_TMP")
        if (!tmpDir.isDirectory && !tmpDir.mkdirs()) return Outcome.Failed("The file could not be put into the virtual phone.")
        val name = "nestbox-install-${System.currentTimeMillis()}.apk"
        val apk = File(tmpDir, name)
        try {
            try {
                val input = context.contentResolver.openInputStream(uri)
                    ?: return Outcome.Failed("The file could not be opened.")
                input.use { src -> apk.outputStream().use { src.copyTo(it) } }
            } catch (e: Exception) {
                val full = e.message?.contains("ENOSPC") == true || e.message?.contains("No space") == true
                return Outcome.Failed(
                    if (full) "Your phone is out of storage. Free some space and try again."
                    else "The file could not be read: ${e.message}",
                )
            }
            // Readable by every guest uid: pm runs as root, but the guest's
            // package manager (uid system) opens the file as well.
            apk.setReadable(true, false)

            // Name it and check it before installing, from the phone's own
            // parser and the zip's entries (ApkCheck).
            val pm = context.packageManager
            val info = pm.getPackageArchiveInfo(apk.path, 0)
                ?: return Outcome.Failed(ApkCheck.notAnApp(ApkCheck.archive(apk)))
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
            ApkCheck.problem(app, sys)?.let { p -> return Outcome.Failed(whereElse(context, app, id)?.let { "$p\n\n$it" } ?: p) }

            // pm is a shell script; the loader starts native programs only.
            val testOnly = ai != null && (ai.flags and ApplicationInfo.FLAG_TEST_ONLY) != 0
            fun pmInstall(internal: Boolean): GuestShell.Result {
                val r = GuestShell.run(
                    context,
                    listOf("/system/bin/sh", "/system/bin/pm", "install") + ApkCheck.pmFlags(testOnly, internal) +
                        "$GUEST_TMP/$name",
                    300,
                    id,
                )
                Log.i(Vm.TAG, "pm install ${info.packageName}: exit ${r.exitCode}: ${r.output.trim()}")
                return r
            }
            // A pm that does not know -f (none seen) gets a second try without it.
            val r = pmInstall(internal = true).let { if (ApkCheck.unknownOption(it.output)) pmInstall(internal = false) else it }
            return if (ApkCheck.pmSucceeded(r.output)) {
                Outcome.Installed(label, info.packageName)
            } else {
                Outcome.Failed(ApkCheck.pmFailure(r.output, app, sys))
            }
        } finally {
            apk.delete()
        }
    }

    /** Where [app] would go instead of the virtual phone [running], if anywhere ([ApkCheck.hint]). */
    fun whereElse(context: Context, app: ApkCheck.App, running: String): String? {
        val phones = Library.containers(context.filesDir).filter { it.id != running }
            .map { it.name to ApkCheck.system(Vm.containerDir(context, it.id)) }
        val roms = Library.roms(context.filesDir)
        val have = roms.map { it.androidApi }.toSet()
        return ApkCheck.hint(
            app,
            phones,
            roms.map { ApkCheck.system(it) },
            RomCatalog.entries.filter { it.androidApi !in have }.map { ApkCheck.system(it) },
        )
    }
}
