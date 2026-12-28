package org.nestbox.app

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.net.LocalSocket
import android.net.LocalSocketAddress
import java.io.File
import java.io.IOException

/** Where containers live (docs/specs/container-layout.md section 1). */
object Vm {
    const val TAG = "Nestbox"

    /** This phone runs 32-bit programs (some, like the POCO F6, are 64-bit only). */
    val host32Bit: Boolean get() = android.os.Build.SUPPORTED_32_BIT_ABIS.isNotEmpty()

    /**
     * The APK has `nb-a32`, which runs a guest's 32-bit programs on any
     * 64-bit phone (docs/specs/arm32-translation.md).
     */
    fun canTranslate32(context: Context) = File(context.applicationInfo.nativeLibraryDir, "libnb_a32.so").exists()

    /**
     * The guest in [dir] runs its 32-bit programs under `nb-a32` (spec
     * section 3.8): its system has 32-bit code and this phone has no 32-bit
     * support, or the user forced it ([Library.Settings.translate32]).
     */
    fun translate32(
        dir: File,
        canTranslate: Boolean,
        host32: Boolean = host32Bit,
        settings: Library.Settings = Library.settings(dir),
    ) = canTranslate && Library.needs32Bit(Library.containerAbis(dir)) && (!host32 || settings.translate32)

    /** A guest whose system has 32-bit code can start here: natively or translated. */
    fun canRun32(canTranslate: Boolean, host32: Boolean = host32Bit) = host32 || canTranslate

    /** The container `nb.py guest setup` creates; the default everywhere. */
    const val DEFAULT_CONTAINER = "main"

    fun containerDir(context: Context, id: String = DEFAULT_CONTAINER) = File(context.filesDir, "containers/$id")

    /** The user let Nestbox record from the microphone (for the guest's, audio.md). */
    fun mayRecord(context: Context) =
        context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

    /** The user let Nestbox use this phone's location (for host GPS, gps.md). */
    fun mayLocate(context: Context) =
        context.checkSelfPermission(Manifest.permission.ACCESS_FINE_LOCATION) == PackageManager.PERMISSION_GRANTED ||
            context.checkSelfPermission(Manifest.permission.ACCESS_COARSE_LOCATION) == PackageManager.PERMISSION_GRANTED

    /**
     * Debuggable builds: a test tone in place of the microphone, from the
     * frequency in the container's `mic-test-tone` (tests, audio.md); 0 if none.
     */
    fun micTestTone(dir: File): Int = try {
        File(dir, "mic-test-tone").takeIf { it.exists() }?.readText()?.trim()?.toIntOrNull() ?: 0
    } catch (_: IOException) {
        0
    }

    /** A root file system has been extracted into the container. */
    fun isInstalled(context: Context, id: String = DEFAULT_CONTAINER) =
        File(containerDir(context, id), "root/system/build.prop").exists()

    /** The default screen's size, for layout before the running guest's is known (card K8: [Library.Screen]). */
    val WIDTH = Library.Screen.DEFAULT.width
    val HEIGHT = Library.Screen.DEFAULT.height

    /**
     * The supervisor's socket for the GPU renderer. It exists while a guest
     * runs with GPU rendering.
     */
    fun glSocket(context: Context, id: String = DEFAULT_CONTAINER) = File(containerDir(context, id), "run/gl")

    /** The supervisor's socket for the display; it exists while a guest runs. */
    fun hostSocket(context: Context, id: String = DEFAULT_CONTAINER) = File(containerDir(context, id), "run/host")

    /**
     * True if a supervisor answers on the socket. The file alone proves
     * nothing: it stays behind when the supervisor is killed.
     */
    fun isRunning(context: Context, id: String = DEFAULT_CONTAINER): Boolean {
        val path = hostSocket(context, id)
        if (!path.exists()) return false
        val s = LocalSocket(LocalSocket.SOCKET_SEQPACKET)
        return try {
            s.connect(LocalSocketAddress(path.path, LocalSocketAddress.Namespace.FILESYSTEM))
            true
        } catch (_: IOException) {
            false
        } finally {
            try {
                s.close()
            } catch (_: IOException) {
            }
        }
    }

    /**
     * The container whose supervisor answers, if any. Blocking socket
     * probes: call it off the main thread.
     */
    fun runningContainer(context: Context): String? = runningContainers(context).firstOrNull()?.id

    /** Every container whose supervisor answers (card P5); blocking, as [runningContainer]. */
    fun runningContainers(context: Context): List<Library.Container> =
        Library.containers(context.filesDir).filter { isRunning(context, it.id) }
}
