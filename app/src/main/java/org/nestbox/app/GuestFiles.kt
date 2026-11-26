package org.nestbox.app

import android.content.Context
import android.util.Log
import java.io.File

/**
 * Files the app adds to the guest system before it boots.
 *
 * NestboxNet (guest-net/, card W3) goes to /system/priv-app, where the
 * guest's package manager finds it at boot and grants it its privileged
 * permissions. It comes from the app's assets.
 */
object GuestFiles {
    private const val NET_ASSET = "guest/NestboxNet.apk"
    private const val NET_DIR = "root/system/priv-app/NestboxNet"

    /** Installs or updates the guest's system files. Safe to call before every boot. */
    fun install(context: Context) {
        val dir = File(Vm.containerDir(context), NET_DIR)
        if (!dir.parentFile!!.isDirectory) return // no guest system installed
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
