package org.nestbox.app

import android.content.Context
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
    fun install(context: Context, uri: Uri): Outcome {
        val id = Vm.runningContainer(context) ?: return Outcome.Failed("No virtual phone is running. Start one first.")
        val tmpDir = File(Vm.containerDir(context, id), "root$GUEST_TMP")
        if (!tmpDir.isDirectory && !tmpDir.mkdirs()) return Outcome.Failed("No room in the guest for the file.")
        val name = "nestbox-install-${System.currentTimeMillis()}.apk"
        val apk = File(tmpDir, name)
        try {
            try {
                val input = context.contentResolver.openInputStream(uri)
                    ?: return Outcome.Failed("The file could not be opened.")
                input.use { src -> apk.outputStream().use { src.copyTo(it) } }
            } catch (e: Exception) {
                return Outcome.Failed("The file could not be read: ${e.message}")
            }
            // Readable by every guest uid: pm runs as root, but the guest's
            // package manager (uid system) opens the file as well.
            apk.setReadable(true, false)

            // Name it before installing, from the phone's own parser.
            val info = context.packageManager.getPackageArchiveInfo(apk.path, 0)
                ?: return Outcome.Failed("This is not an Android app (APK) file.")
            info.applicationInfo?.let {
                it.sourceDir = apk.path
                it.publicSourceDir = apk.path
            }
            val label = info.applicationInfo?.loadLabel(context.packageManager)?.toString() ?: info.packageName

            // -r: replace an installed version; -d: allow downgrades of it.
            // pm is a shell script; the loader starts native programs only.
            val r = GuestShell.run(
                context,
                listOf("/system/bin/sh", "/system/bin/pm", "install", "-r", "-d", "$GUEST_TMP/$name"),
                300,
                id,
            )
            Log.i(Vm.TAG, "pm install ${info.packageName}: exit ${r.exitCode}: ${r.output.trim()}")
            return if (r.output.lineSequence().any { it.trim() == "Success" }) {
                Outcome.Installed(label, info.packageName)
            } else {
                Outcome.Failed(failureText(r.output))
            }
        } finally {
            apk.delete()
        }
    }

    /** The reason pm gives, in words where we know it. */
    private fun failureText(output: String): String {
        val code = Regex("""Failure \[([A-Z_]+)""").find(output)?.groupValues?.get(1)
        return when (code) {
            null -> output.trim().lines().lastOrNull()?.ifBlank { null } ?: "The guest did not answer."
            "INSTALL_FAILED_OLDER_SDK" -> "The app needs a newer Android than the guest has."
            "INSTALL_FAILED_NO_MATCHING_ABIS" -> "The app has no code for this guest's processor."
            "INSTALL_FAILED_INSUFFICIENT_STORAGE" -> "The guest is out of storage."
            "INSTALL_PARSE_FAILED_NO_CERTIFICATES", "INSTALL_PARSE_FAILED_UNEXPECTED_EXCEPTION" ->
                "The guest cannot read this APK (signature or format too new)."
            "INSTALL_FAILED_UPDATE_INCOMPATIBLE" ->
                "A version with a different signature is installed in the guest. Uninstall it there first."
            else -> code
        }
    }
}
