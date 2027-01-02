package org.nestbox.app

import android.content.Context
import android.util.Log
import java.io.File

/**
 * Files the app adds to the guest system before it boots.
 *
 * NestboxNet (guest-net/, card W3) goes to /system/priv-app, where the
 * guest's package manager finds it at boot and grants it its privileged
 * permissions. It comes from the app's assets. Nestbox's own ROMs have it
 * built in (card R7; `ro.nestbox.guest_net=rom` in its build.prop); the
 * app's copy replaces it there too, so that a ROM needs no new build for a
 * newer NestboxNet (network.md section 6).
 *
 * NestboxDisplay (guest-display/, display rotation, display-input.md
 * section 11) goes to /system/priv-app as well, for every ROM: no ROM
 * builds it in.
 *
 * NestboxLocation (guest-location/, the "network" location provider, gps.md)
 * goes there too, if the ROM has the signature it needs.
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
    /**
     * The same app signed with AOSP's test platform key, for Android 11 and
     * later: registering a network needs NETWORK_FACTORY there, a signature
     * permission, and the ROMs Nestbox runs are signed with that key
     * (test-keys; network.md section 6). Without it the guest had no default
     * network on 11 to 13.
     */
    private const val NET_PLATFORM_ASSET = "guest/NestboxNet-platform.apk"
    private const val NET_PLATFORM_API = 30
    private const val NET_DIR = "root/system/priv-app/NestboxNet"

    private fun romHasNet(context: Context, id: String): Boolean = try {
        File(Vm.containerDir(context, id), "root/system/build.prop").useLines { lines ->
            lines.any { it.trim() == "ro.nestbox.guest_net=rom" }
        }
    } catch (_: Exception) {
        false
    }

    private const val DISPLAY_ASSET = "guest/NestboxDisplay.apk"
    private const val DISPLAY_NAME = "NestboxDisplay"
    private const val DISPLAY_FILES = "root/data/data/org.nestbox.guest.display/files"

    /** The guest screen's rotation, written by NestboxDisplay (0 to 3). */
    fun rotationFile(context: Context, id: String) = File(Vm.containerDir(context, id), "$DISPLAY_FILES/rotation")

    /** The rotation the host asks the guest for; NestboxDisplay creates it. */
    fun rotationRequestFile(context: Context, id: String) =
        File(Vm.containerDir(context, id), "$DISPLAY_FILES/request")

    private const val LOCATION_ASSET = "guest/NestboxLocation.apk"
    private const val LOCATION_NAME = "NestboxLocation"
    /** From here on the system looks for its apps in folders of their own. */
    private const val APP_FOLDERS_API = 21

    private fun installLocation(context: Context, id: String, privApp: File) {
        installApp(context, id, privApp, LOCATION_ASSET, LOCATION_NAME, romHasTestKeys(context, id))
    }

    /** The guest app [name] where this Android looks for it, or nowhere unless [wanted]. */
    private fun installApp(context: Context, id: String, privApp: File, asset: String, name: String, wanted: Boolean) {
        val folders = Library.containerApi(Vm.containerDir(context, id)) >= APP_FOLDERS_API
        val own = File(privApp, name)
        val single = File(privApp, "$name.apk")
        if (!wanted || !folders) own.deleteRecursively()
        if (!wanted || folders) single.delete()
        if (wanted) copyApk(context, asset, if (folders) own else privApp)
    }

    /**
     * Whether the ROM is signed with AOSP's test keys, as NestboxLocation is.
     * It shares the system's uid: under another signature Android 4.4 leaves
     * it out, and newer versions may not start.
     */
    private fun romHasTestKeys(context: Context, id: String): Boolean = try {
        File(Vm.containerDir(context, id), "root/system/build.prop").useLines { lines ->
            lines.any { it.trim() == "ro.build.tags=test-keys" }
        }
    } catch (_: Exception) {
        false
    }

    /** Installs or updates the guest's system files. Safe to call before every boot. */
    fun install(context: Context, id: String = Vm.DEFAULT_CONTAINER) {
        linkShared(context, id)
        val root = File(Vm.containerDir(context, id), "root/system/priv-app")
        if (!root.isDirectory) return // no guest system installed
        // Also over the copy built into Nestbox's own ROMs (card R7): the
        // app's is newer (it presents the network as Wi-Fi), and its
        // privileged permissions come from /system/priv-app, not from the
        // signature. The ROM's precompiled code belongs to the ROM's copy.
        val netDir = File(Vm.containerDir(context, id), NET_DIR)
        if (romHasNet(context, id)) {
            File(netDir, "oat").deleteRecursively()
            forgetPrecompiled(context, id, NET_DIR.removePrefix("root/") + "/")
        }
        val netAsset = if (Library.containerApi(Vm.containerDir(context, id)) >= NET_PLATFORM_API) {
            NET_PLATFORM_ASSET
        } else {
            NET_ASSET
        }
        copyApk(context, netAsset, netDir, "NestboxNet.apk")
        installApp(context, id, root, DISPLAY_ASSET, DISPLAY_NAME, true)
        installLocation(context, id, root)
        writeFile(File(Vm.containerDir(context, id), PRIVAPP_FILE), PRIVAPP_XML.toByteArray())
    }

    /**
     * The privileged permissions of the guest apps above. From Android 8 a
     * privileged app's permissions must also be listed in such a file; on
     * Android 11 (card E11, `ro.control_privapp_permissions=enforce`)
     * system_server stops at boot otherwise. Older versions skip the tag.
     */
    private const val PRIVAPP_FILE = "root/system/etc/permissions/privapp-permissions-nestbox.xml"
    private val PRIVAPP_XML = """
        <?xml version="1.0" encoding="utf-8"?>
        <!-- Written by the Nestbox app before every boot. -->
        <permissions>
            <privapp-permissions package="org.nestbox.guest.net">
                <permission name="android.permission.CONNECTIVITY_INTERNAL"/>
            </privapp-permissions>
            <privapp-permissions package="org.nestbox.guest.location">
                <permission name="android.permission.INSTALL_LOCATION_PROVIDER"/>
                <permission name="android.permission.WRITE_SECURE_SETTINGS"/>
            </privapp-permissions>
        </permissions>
    """.trimIndent() + "\n"

    /**
     * Takes the ROM's precompiled files under [prefix] (relative to root/)
     * off the container's list, so that nb-run no longer restores them
     * before a boot (container-layout.md section 4.1), and drops its copies
     * of them.
     */
    private fun forgetPrecompiled(context: Context, id: String, prefix: String) {
        val dir = Vm.containerDir(context, id)
        val list = File(dir, "precompiled")
        try {
            if (!list.isFile) return
            val lines = list.readLines()
            val gone = lines.filter { it.startsWith(prefix) }
            if (gone.isEmpty()) return
            val tmp = File(dir, "precompiled.tmp")
            tmp.writeText(lines.filterNot { it.startsWith(prefix) }.joinToString("") { "$it\n" })
            if (!tmp.renameTo(list)) throw IllegalStateException("rename failed")
            for (g in gone) File(dir, "precompiled.keep/${g.replace('/', '%')}.zst").delete()
        } catch (e: Exception) {
            Log.e(Vm.TAG, "cannot update ${list.path}", e)
        }
    }

    /** Writes [bytes] to [target], readable by every guest uid, unless it holds them already. */
    private fun writeFile(target: File, bytes: ByteArray) {
        try {
            if (target.isFile && target.length() == bytes.size.toLong() && target.readBytes().contentEquals(bytes)) {
                return
            }
            val dir = target.parentFile ?: return
            if (!dir.isDirectory) return // not a system this file belongs in
            val tmp = File(dir, "${target.name}.tmp")
            tmp.writeBytes(bytes)
            tmp.setReadable(true, false)
            if (!tmp.renameTo(target)) throw IllegalStateException("rename failed")
            Log.i(Vm.TAG, "installed ${target.path}")
        } catch (e: Exception) {
            Log.e(Vm.TAG, "cannot write ${target.name}", e)
        }
    }

    /** The app's copy of a guest APK into [dir], unless it is there already. */
    private fun copyApk(context: Context, asset: String, dir: File, name: String = asset.substringAfterLast('/')) {
        val target = File(dir, name)
        try {
            val bytes = context.assets.open(asset).use { it.readBytes() }
            if (target.isFile && target.length() == bytes.size.toLong() && target.readBytes().contentEquals(bytes)) {
                return
            }
            dir.mkdirs()
            // Readable by every guest uid: the package manager scans it as
            // "system", and the app's own process loads it.
            dir.setReadable(true, false)
            dir.setExecutable(true, false)
            val tmp = File(dir, "$name.tmp")
            tmp.writeBytes(bytes)
            tmp.setReadable(true, false)
            if (!tmp.renameTo(target)) throw IllegalStateException("rename failed")
            Log.i(Vm.TAG, "installed ${target.path} (${bytes.size} bytes)")
        } catch (e: Exception) {
            Log.e(Vm.TAG, "cannot install the guest app $name", e)
        }
    }
}
