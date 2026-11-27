package org.nestbox.app

import android.content.Context
import android.util.Log
import java.io.File

/**
 * Files the app adds to the guest system before it boots.
 *
 * NestboxNet (guest-net/, card W3) goes to /system/priv-app, where the
 * guest's package manager finds it at boot and grants it its privileged
 * permissions. It comes from the app's assets. Nestbox's own ROM has it
 * built in (card R7; `ro.nestbox.guest_net=rom` in its build.prop), and its
 * copy is left alone.
 *
 * The shared folder (card X2): the guest's /sdcard/Shared is a link to the
 * app's folder on the phone's shared storage, Android/data/<app>/files/
 * Shared, which the phone's file manager and a PC over USB can reach.
 */
object GuestFiles {
    /** The phone side of the guest's /sdcard/Shared. */
    fun sharedDir(context: Context): File? = context.getExternalFilesDir("Shared")

    /** /sdcard is /data/media/0 for the guest's first user. */
    private const val SHARED_LINK = "root/data/media/0/Shared"

    private fun linkShared(context: Context, id: String) {
        if (!Vm.isInstalled(context, id)) return
        val target = sharedDir(context) ?: return
        target.mkdirs()
        val link = File(Vm.containerDir(context, id), SHARED_LINK)
        try {
            val path = link.toPath()
            if (java.nio.file.Files.isSymbolicLink(path)) {
                if (java.nio.file.Files.readSymbolicLink(path).toString() == target.absolutePath) return
                java.nio.file.Files.delete(path)
            } else if (link.exists()) {
                // A real folder the guest made: leave it alone.
                return
            }
            link.parentFile?.mkdirs()
            // An absolute link target is a host path (docs/specs/paths.md):
            // the kernel follows it for every guest process.
            java.nio.file.Files.createSymbolicLink(path, target.toPath())
        } catch (e: Exception) {
            Log.e(Vm.TAG, "cannot link the shared folder", e)
        }
    }

    private const val NET_ASSET = "guest/NestboxNet.apk"
    private const val NET_DIR = "root/system/priv-app/NestboxNet"

    private fun romHasNet(context: Context, id: String): Boolean = try {
        File(Vm.containerDir(context, id), "root/system/build.prop").useLines { lines ->
            lines.any { it.trim() == "ro.nestbox.guest_net=rom" }
        }
    } catch (_: Exception) {
        false
    }

    /** Installs or updates the guest's system files. Safe to call before every boot. */
    fun install(context: Context, id: String = Vm.DEFAULT_CONTAINER) {
        linkShared(context, id)
        val dir = File(Vm.containerDir(context, id), NET_DIR)
        if (!dir.parentFile!!.isDirectory) return // no guest system installed
        if (romHasNet(context, id)) return
        val target = File(dir, "NestboxNet.apk")
        try {
            val bytes = context.assets.open(NET_ASSET).use { it.readBytes() }
            if (target.isFile && target.length() == bytes.size.toLong() && target.readBytes().contentEquals(bytes)) {
                return
            }
            dir.mkdirs()
            // Readable by every guest uid: the package manager scans it as
            // "system", and the app's own process loads it.
            dir.setReadable(true, false)
            dir.setExecutable(true, false)
            val tmp = File(dir, "NestboxNet.apk.tmp")
            tmp.writeBytes(bytes)
            tmp.setReadable(true, false)
            if (!tmp.renameTo(target)) throw IllegalStateException("rename failed")
            Log.i(Vm.TAG, "installed ${target.path} (${bytes.size} bytes)")
        } catch (e: Exception) {
            Log.e(Vm.TAG, "cannot install the guest network app", e)
        }
    }
}
