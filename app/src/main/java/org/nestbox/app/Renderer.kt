package org.nestbox.app

import android.net.LocalSocket
import android.net.LocalSocketAddress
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

    /**
     * Loads and starts the renderer, for a guest screen of [width] x
     * [height]. Called before each guest starts: the renderer outlives a
     * guest, and the next one may have another screen size. False if this
     * phone cannot run it.
     *
     * With [cpu] it loads SwiftShader's libraries from [libDir] instead of
     * the phone's; a renderer already running keeps what it runs on.
     */
    private var identity: String? = null

    /**
     * "vendor renderer" of the phone's GL, asked in a throw-away EGL context
     * before the renderer loads its libraries. Lets us tell a Mali GPU (which
     * needs the GLES render engine on Android 12+) from the rest.
     */
    @Synchronized
    fun gpuIdentity(): String {
        identity?.let { return it }
        var d: android.opengl.EGLDisplay? = null
        var c: android.opengl.EGLContext? = null
        var surf: android.opengl.EGLSurface? = null
        try {
            d = android.opengl.EGL14.eglGetDisplay(android.opengl.EGL14.EGL_DEFAULT_DISPLAY)
            val maj = IntArray(1)
            val min = IntArray(1)
            if (!android.opengl.EGL14.eglInitialize(d, maj, 0, min, 0)) {
                identity = ""
                return ""
            }
            val cfg = arrayOfNulls<android.opengl.EGLConfig>(1)
            val n = IntArray(1)
            val attrs = intArrayOf(
                android.opengl.EGL14.EGL_RENDERABLE_TYPE, android.opengl.EGL14.EGL_OPENGL_ES2_BIT,
                android.opengl.EGL14.EGL_NONE,
            )
            android.opengl.EGL14.eglChooseConfig(d, attrs, 0, cfg, 0, 1, n, 0)
            android.opengl.EGL14.eglBindAPI(android.opengl.EGL14.EGL_OPENGL_ES_API)
            c = android.opengl.EGL14.eglCreateContext(
                d, cfg[0], android.opengl.EGL14.EGL_NO_CONTEXT,
                intArrayOf(android.opengl.EGL14.EGL_CONTEXT_CLIENT_VERSION, 2, android.opengl.EGL14.EGL_NONE), 0,
            )
            surf = android.opengl.EGL14.eglCreatePbufferSurface(
                d, cfg[0],
                intArrayOf(
                    android.opengl.EGL14.EGL_WIDTH, 1,
                    android.opengl.EGL14.EGL_HEIGHT, 1,
                    android.opengl.EGL14.EGL_NONE,
                ), 0,
            )
            android.opengl.EGL14.eglMakeCurrent(d, surf, surf, c)
            identity = (android.opengl.GLES20.glGetString(android.opengl.GLES20.GL_VENDOR) ?: "") + " " +
                (android.opengl.GLES20.glGetString(android.opengl.GLES20.GL_RENDERER) ?: "")
            android.opengl.EGL14.eglMakeCurrent(
                d, android.opengl.EGL14.EGL_NO_SURFACE, android.opengl.EGL14.EGL_NO_SURFACE,
                android.opengl.EGL14.EGL_NO_CONTEXT,
            )
            android.opengl.EGL14.eglDestroySurface(d, surf)
            android.opengl.EGL14.eglDestroyContext(d, c)
            android.opengl.EGL14.eglTerminate(d)
        } catch (_: Throwable) {
            if (identity == null) identity = ""
        }
        return identity ?: ""
    }

    /** A Mali GPU (Arm, Exynos, Tensor): Android 12+ needs the GLES render engine there. */
    fun isMali(): Boolean = gpuIdentity().contains("Mali", ignoreCase = true)

    @Synchronized
    fun start(width: Int, height: Int, cpu: Boolean = false, libDir: String = ""): Boolean {
        if (started) return nativeStart(width, height)
        if (cpu) {
            // Read by the renderer's dispatch tables when they load
            // (libOpenGLESDispatch); SwiftShader's EGL finds its GLES
            // libraries next to itself.
            Os.setenv("ANDROID_EGL_LIB", "$libDir/libEGL_swiftshader.so", true)
            Os.setenv("ANDROID_GLESv2_LIB", "$libDir/libGLESv2_swiftshader.so", true)
            Os.setenv("ANDROID_GLESv1_LIB", "$libDir/libGLESv1_CM_swiftshader.so", true)
        }
        started = try {
            System.loadLibrary("nbrender")
            nativeStart(width, height)
        } catch (e: UnsatisfiedLinkError) {
            Log.e(TAG, "renderer library missing", e)
            false
        }
        if (started) onCpu = cpu
        return started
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
