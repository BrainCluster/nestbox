package org.nestbox.app

import android.net.LocalSocket
import android.net.LocalSocketAddress
import android.opengl.EGL14
import android.opengl.EGLConfig
import android.opengl.GLES20
import android.os.ParcelFileDescriptor
import android.system.Os
import android.util.Log
import android.view.Surface
import java.io.File
import java.io.IOException
import kotlin.concurrent.thread

/**
 * The GPU renderer (renderer/, libnbrender.so): replays the guest's
 * OpenGL ES calls on the phone's GPU.
 *
 * It lives in the app's process for as long as the process does. The
 * supervisor sends it one descriptor per guest GL connection over the
 * container's `gl` socket (docs/specs/display-input.md section 9).
 *
 * It runs on the phone's OpenGL ES or, where the GPU cannot run it, on
 * SwiftShader's, which draws with the CPU (card G15, renderer/README.md).
 * One of them for the whole process: the first start decides.
 */
object Renderer {
    private const val TAG = "NestboxGL"

    @Volatile
    var started = false
        private set

    @Volatile
    private var feeder: Thread? = null

    @Volatile
    private var feederSocket: LocalSocket? = null

    private external fun nativeStart(width: Int, height: Int): Boolean
    private external fun nativeAddClient(fd: Int): Boolean
    private external fun nativeSetSurface(
        surface: Surface?, width: Int, height: Int, fbWidth: Int, fbHeight: Int, rotation: Int,
    ): Boolean
    private external fun nativeRepaint()
    private external fun nativeSetNoHostErrors(on: Boolean)
    private external fun nativeSetGles3(on: Boolean): Boolean
    private external fun nativeShot(path: String): Boolean

    /**
     * Writes the next frame the guest posts to [file] (card G11): width,
     * height and row direction as three little-endian int32, then RGBA
     * rows. For the test driver; false if no frame came within 5 s.
     */
    fun shot(file: File): Boolean = started && nativeShot(file.path)
    private external fun nativeSetFrameCounter(fd: Int, trailerOffset: Int): Boolean

    /**
     * Gives the renderer the guest framebuffer's frame counter, so that a
     * GPU-rendered guest counts its frames where the software one does
     * (docs/specs/display-input.md section 2).
     */
    private fun attachFrameCounter(hostSocket: File) {
        val s = LocalSocket(LocalSocket.SOCKET_SEQPACKET)
        try {
            s.connect(LocalSocketAddress(hostSocket.path, LocalSocketAddress.Namespace.FILESYSTEM))
            val hello = ByteArray(16)
            val n = s.inputStream.read(hello)
            val fds = s.ancillaryFileDescriptors
            if (n != 16 || fds == null || fds.isEmpty()) {
                Log.w(TAG, "no frame counter from the supervisor")
                return
            }
            val smem = java.nio.ByteBuffer.wrap(hello).order(java.nio.ByteOrder.LITTLE_ENDIAN).getInt(12)
            for ((i, fd) in fds.withIndex()) {
                if (i == 0) {
                    nativeSetFrameCounter(ParcelFileDescriptor.dup(fd).detachFd(), smem)
                }
                android.system.Os.close(fd)
            }
        } catch (e: Exception) {
            Log.w(TAG, "frame counter not attached: $e")
        } finally {
            try {
                s.close()
            } catch (_: IOException) {
            }
        }
    }

    /** True once started on SwiftShader rather than the phone's GPU. */
    @Volatile
    var onCpu = false
        private set

    /** True once started with ANGLE instead of the phone's own GL driver. */
    @Volatile
    var onAngle = false
        private set

    /** The phone's GPU was tried in this process and cannot run the renderer. */
    @Volatile
    private var gpuFailed = false

    /** ANGLE was asked for in this process and could not be used; the phone's driver runs instead. */
    @Volatile
    private var angleFailed = false

    // Probe the phone's driver only once per slot, before loading the renderer.
    private val identity by lazy {
        try {
            probeGpuIdentity()
        } catch (e: Throwable) {
            Log.w(TAG, "could not identify the GPU", e)
            ""
        }
    }

    /** The phone's GL vendor and renderer, cached after the first probe. */
    fun gpuIdentity(): String = identity

    /** GL vendor and renderer in a throw-away context. An unknown GPU keeps its own driver. */
    private fun probeGpuIdentity(): String {
        val d = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY)
        if (d == EGL14.EGL_NO_DISPLAY) return ""
        var c = EGL14.EGL_NO_CONTEXT
        var surf = EGL14.EGL_NO_SURFACE
        try {
            val major = IntArray(1)
            val minor = IntArray(1)
            if (!EGL14.eglInitialize(d, major, 0, minor, 0)) return ""
            val cfg = arrayOfNulls<EGLConfig>(1)
            val n = IntArray(1)
            val attrs = intArrayOf(
                EGL14.EGL_SURFACE_TYPE, EGL14.EGL_PBUFFER_BIT,
                EGL14.EGL_RENDERABLE_TYPE, EGL14.EGL_OPENGL_ES2_BIT, EGL14.EGL_NONE,
            )
            if (!EGL14.eglChooseConfig(d, attrs, 0, cfg, 0, 1, n, 0) || n[0] == 0) return ""
            if (!EGL14.eglBindAPI(EGL14.EGL_OPENGL_ES_API)) return ""
            c = EGL14.eglCreateContext(
                d, cfg[0], EGL14.EGL_NO_CONTEXT, intArrayOf(EGL14.EGL_CONTEXT_CLIENT_VERSION, 2, EGL14.EGL_NONE), 0,
            )
            if (c == EGL14.EGL_NO_CONTEXT) return ""
            surf = EGL14.eglCreatePbufferSurface(
                d, cfg[0], intArrayOf(EGL14.EGL_WIDTH, 1, EGL14.EGL_HEIGHT, 1, EGL14.EGL_NONE), 0,
            )
            if (surf == EGL14.EGL_NO_SURFACE || !EGL14.eglMakeCurrent(d, surf, surf, c)) return ""
            return GLES20.glGetString(GLES20.GL_VENDOR).orEmpty() + " " + GLES20.glGetString(GLES20.GL_RENDERER).orEmpty()
        } finally {
            if (c != EGL14.EGL_NO_CONTEXT && EGL14.eglGetCurrentContext() == c) {
                EGL14.eglMakeCurrent(d, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT)
            }
            if (surf != EGL14.EGL_NO_SURFACE) EGL14.eglDestroySurface(d, surf)
            if (c != EGL14.EGL_NO_CONTEXT) EGL14.eglDestroyContext(d, c)
            EGL14.eglTerminate(d)
        }
    }

    /** Match the GPU, not the maker of the SoC. */
    fun isMali(gl: String = gpuIdentity()): Boolean = gl.contains("Mali", ignoreCase = true)

    /**
     * Whether a guest should draw through ANGLE on Vulkan: on a Mali GPU while
     * the per-phone setting [angleSetting] is on. Not limited by the guest's
     * Android version: on the Mali-G720 the phone's GL driver drew the layers
     * wrongly for every guest from Android 4.4 to 11 (Android 4.4 black and
     * flickering, Android 5.1 with the launcher crashing, Android 7.1 faded
     * then black, Android 11 with a black wallpaper and striped status bar),
     * and ANGLE on Vulkan drew all of them correctly. When ANGLE cannot be
     * loaded or started, [start] falls back to the phone's GL driver, then
     * SwiftShader, as before.
     */
    internal fun angleWanted(angleSetting: Boolean, mali: Boolean): Boolean = angleSetting && mali

    /** Whether a start in this process can still draw on the CPU ([cpu]) or the phone's GPU, as asked. */
    fun fits(cpu: Boolean, angle: Boolean = false): Boolean =
        fits(cpu, angle, started, onCpu, onAngle, gpuFailed, angleFailed)

    /**
     * [fits]'s rule: a renderer that runs stays, and its driver too; where the
     * GPU has failed, or ANGLE was asked for and could not be used, no other
     * process does better.
     */
    internal fun fits(
        cpu: Boolean, angle: Boolean, started: Boolean, onCpu: Boolean, onAngle: Boolean, gpuFailed: Boolean,
        angleFailed: Boolean = false,
    ): Boolean = when {
        !started -> true
        cpu -> onCpu
        gpuFailed -> true
        else -> !onCpu && (onAngle == angle || angleFailed)
    }

    /** The directories searched for ANGLE's libraries, in order. */
    internal fun angleDirs(libDir: String): List<String> =
        listOf(libDir, "/system/lib64", "/system_ext/lib64", "/product/lib64", "/vendor/lib64", "/odm/lib64")
            .filter { it.isNotEmpty() }

    /** The first of [angleDirs] that holds all three of ANGLE's libraries. */
    private fun angleDir(libDir: String): String? = angleDirs(libDir).firstOrNull { d ->
        File(d, "libEGL_angle.so").isFile && File(d, "libGLESv2_angle.so").isFile &&
            File(d, "libGLESv1_CM_angle.so").isFile
    }

    /** Loads the renderer library and starts it with the driver its environment names. */
    private fun load(width: Int, height: Int): Boolean = try {
        System.loadLibrary("nbrender")
        nativeStart(width, height)
    } catch (e: UnsatisfiedLinkError) {
        Log.e(TAG, "renderer library missing", e)
        false
    }

    /** Return to the phone's own GL libraries after a renderer-specific attempt. */
    private fun clearDriverEnvironment() {
        Os.unsetenv("ANDROID_EGL_LIB")
        Os.unsetenv("ANDROID_GLESv2_LIB")
        Os.unsetenv("ANDROID_GLESv1_LIB")
        Os.unsetenv("ANGLE_DEFAULT_PLATFORM")
    }

    /**
     * Android 9's UI toolkit asks for GL errors after every call it makes,
     * about 190 times a frame, and waited for this renderer each time. Its
     * GL library can answer by itself (display-input.md section 9.5). Apps
     * there then do not see the errors only the phone's driver finds, so
     * the other versions, which gain nothing, keep asking.
     */
    internal fun hidesHostErrors(api: Int): Boolean = api == 28

    /** Whether the guest's GL library can use OpenGL ES 3 (display-input.md section 9.8). */
    internal fun knowsGles3(api: Int): Boolean = api >= 28

    /**
     * Tells the started renderer the Android version (API level) of the
     * guest that starts next. True if that guest is offered OpenGL ES 3,
     * which this phone's driver must have too; never with [gles3] false.
     */
    fun setGuestApi(api: Int, gles3: Boolean = true): Boolean {
        if (!started) return false
        nativeSetNoHostErrors(hidesHostErrors(api))
        return nativeSetGles3(gles3 && knowsGles3(api))
    }

    /**
     * Loads and starts the renderer, for a guest screen of [width] x
     * [height]. Called before each guest starts: the renderer outlives a
     * guest, and the next one may have another screen size. False if this
     * phone cannot run it.
     *
     * With [cpu] it loads SwiftShader's libraries from [libDir] instead of
     * the phone's; a renderer already running keeps what it runs on.
     *
     * With [angle] (and not [cpu]) it loads ANGLE's EGL and GLES from the
     * first of [angleDirs] that has all three, on Vulkan. The phone may not
     * ship them or let the app load them; if ANGLE cannot be loaded or
     * started, the phone's own GL driver is tried before this fails. A
     * renderer already running keeps its driver.
     */
    @Synchronized
    fun start(width: Int, height: Int, cpu: Boolean = false, libDir: String = "", angle: Boolean = false): Boolean {
        if (started) return nativeStart(width, height)
        if (cpu) {
            // Read by the renderer's dispatch tables when they load
            // (libOpenGLESDispatch); SwiftShader's EGL finds its GLES
            // libraries next to itself.
            Os.setenv("ANDROID_EGL_LIB", "$libDir/libEGL_swiftshader.so", true)
            Os.setenv("ANDROID_GLESv2_LIB", "$libDir/libGLESv2_swiftshader.so", true)
            Os.setenv("ANDROID_GLESv1_LIB", "$libDir/libGLESv1_CM_swiftshader.so", true)
            val ok = load(width, height)
            if (ok) {
                started = true
                onCpu = true
                onAngle = false
            }
            return ok
        }
        if (angle) {
            val dir = angleDir(libDir)
            if (dir != null) {
                Os.setenv("ANDROID_EGL_LIB", "$dir/libEGL_angle.so", true)
                Os.setenv("ANDROID_GLESv2_LIB", "$dir/libGLESv2_angle.so", true)
                Os.setenv("ANDROID_GLESv1_LIB", "$dir/libGLESv1_CM_angle.so", true)
                Os.setenv("ANGLE_DEFAULT_PLATFORM", "vulkan", true)
                if (load(width, height)) {
                    started = true
                    onCpu = false
                    onAngle = true
                    return true
                }
                Log.w(TAG, "ANGLE did not start from $dir; using the phone's GL driver")
                angleFailed = true
                clearDriverEnvironment()
            } else {
                Log.w(TAG, "no ANGLE libraries found; using the phone's GL driver")
                angleFailed = true
            }
        }
        // The phone's own GL driver: libEGL.so, libGLESv1_CM.so, libGLESv2.so.
        clearDriverEnvironment()
        val ok = load(width, height)
        if (ok) {
            started = true
            onCpu = false
            onAngle = false
        } else {
            gpuFailed = true
        }
        return ok
    }

    /**
     * Serves the guest whose supervisor listens on [glSocket], until
     * [disconnect]. Waits for the socket to appear: the supervisor creates
     * it a moment after it starts.
     */
    @Synchronized
    fun connect(glSocket: File) {
        disconnect()
        feeder = thread(name = "nb-gl-feeder") {
            val me = Thread.currentThread()
            var socket: LocalSocket? = null
            while (feeder === me && socket == null) {
                val s = LocalSocket(LocalSocket.SOCKET_SEQPACKET)
                try {
                    s.connect(LocalSocketAddress(glSocket.path, LocalSocketAddress.Namespace.FILESYSTEM))
                    socket = s
                } catch (_: IOException) {
                    s.close()
                    Thread.sleep(50)
                }
            }
            if (socket == null) return@thread
            feederSocket = socket
            Log.i(TAG, "connected to the supervisor")
            attachFrameCounter(File(glSocket.parentFile, "host"))
            val one = ByteArray(1)
            try {
                while (feeder === me) {
                    if (socket.inputStream.read(one) <= 0) break
                    val fds = socket.ancillaryFileDescriptors ?: continue
                    for (fd in fds) {
                        // The native side owns the descriptor from here on. Each
                        // connection opens with a blocking read, so not on this thread.
                        val raw = ParcelFileDescriptor.dup(fd).detachFd()
                        // Nobody else closes the received one.
                        Os.close(fd)
                        thread(name = "nb-gl-accept") { nativeAddClient(raw) }
                    }
                }
            } catch (e: IOException) {
                if (feeder === me) Log.w(TAG, "supervisor connection lost: $e")
            } finally {
                try {
                    socket.close()
                } catch (_: IOException) {
                }
            }
        }
    }

    @Synchronized
    fun disconnect() {
        feeder = null
        try {
            feederSocket?.close()
        } catch (_: IOException) {
        }
        feederSocket = null
    }

    /**
     * Shows the guest on [surface], its frame turned clockwise by [rotation]
     * degrees, or detaches the display when null.
     */
    fun setSurface(surface: Surface?, width: Int, height: Int, fbWidth: Int, fbHeight: Int, rotation: Int): Boolean =
        started && nativeSetSurface(surface, width, height, fbWidth, fbHeight, rotation)

    fun repaint() {
        if (started) nativeRepaint()
    }
}
