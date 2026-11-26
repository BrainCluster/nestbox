package org.nestbox.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.LocalSocket
import android.net.LocalSocketAddress
import android.os.Build
import android.os.IBinder
import android.util.Log
import java.io.File
import java.io.IOException
import kotlin.concurrent.thread

/** Where the one container lives, and whether its guest is running. */
object Vm {
    const val TAG = "Nestbox"
    private const val CONTAINER = "containers/main"

    fun containerDir(context: Context) = File(context.filesDir, CONTAINER)

    /** A root file system has been extracted (for now by `nb.py guest setup`). */
    fun isInstalled(context: Context) = File(containerDir(context), "root/system/build.prop").exists()

    /** Guest display mode; must match nb-abi/src/devipc.rs. */
    const val WIDTH = 720
    const val HEIGHT = 1280

    /**
     * The supervisor's socket for the GPU renderer. It exists while a guest
     * runs with GPU rendering.
     */
    fun glSocket(context: Context) = File(containerDir(context), "run/gl")

    /** The running guest draws through the renderer, not in software. */
    fun usesGpu(context: Context) = Renderer.started && glSocket(context).exists()

    /** The supervisor's socket for the display; it exists while a guest runs. */
    fun hostSocket(context: Context) = File(containerDir(context), "run/host")

    /**
     * True if a supervisor answers on the socket. The file alone proves
     * nothing: it stays behind when the supervisor is killed.
     */
    fun isRunning(context: Context): Boolean {
        val path = hostSocket(context)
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

    /** Starts the guest; [gpu] false makes it render in software. */
    fun start(context: Context, gpu: Boolean = true) {
        context.startForegroundService(
            Intent(context, VmService::class.java).setAction(VmService.ACTION_START)
                .putExtra(VmService.EXTRA_GPU, gpu),
        )
    }

    fun stop(context: Context) {
        context.startService(Intent(context, VmService::class.java).setAction(VmService.ACTION_STOP))
    }
}

/**
 * Keeps the guest alive: runs the supervisor (`libnb_run.so run --boot`) as
 * a child process for as long as the service is in the foreground.
 * Stopping the service sends the supervisor SIGTERM, which takes the whole
 * guest down.
 */
class VmService : Service() {
    companion object {
        const val ACTION_START = "org.nestbox.app.START"
        const val ACTION_STOP = "org.nestbox.app.STOP"

        /** Boolean, default true: render the guest with the phone's GPU. */
        const val EXTRA_GPU = "gpu"
        private const val CHANNEL = "nb-vm"
    }

    @Volatile
    private var process: Process? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // Every start goes to the foreground first, a stop request included:
        // a service started with startForegroundService that stops without
        // having called startForeground gets the whole app process killed
        // a few seconds later, and with it any guest the debug test runner
        // started in the same process.
        goForeground()
        if (intent?.action == ACTION_STOP) {
            stopGuest()
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf()
            return START_NOT_STICKY
        }
        if (process == null) startGuest(intent?.getBooleanExtra(EXTRA_GPU, true) ?: true)
        return START_NOT_STICKY
    }

    private fun goForeground() {
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(NotificationChannel(CHANNEL, "Guest system", NotificationManager.IMPORTANCE_LOW))
        val open = PendingIntent.getActivity(
            this, 0, Intent(this, DisplayActivity::class.java), PendingIntent.FLAG_IMMUTABLE,
        )
        val n = Notification.Builder(this, CHANNEL)
            .setContentTitle("Nestbox guest is running")
            .setSmallIcon(android.R.drawable.stat_notify_sync)
            .setContentIntent(open)
            .setOngoing(true)
            .build()
        if (Build.VERSION.SDK_INT >= 34) {
            startForeground(2, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
        } else {
            startForeground(2, n)
        }
    }

    private fun startGuest(wantGpu: Boolean) {
        val nativeDir = applicationInfo.nativeLibraryDir
        val dir = Vm.containerDir(this)
        val log = File(dir, "log").apply { mkdirs() }
        // The renderer has to be up before the guest's surfaceflinger asks
        // for it. If this phone cannot run it, the guest renders in software.
        val gpu = wantGpu && Renderer.start(Vm.WIDTH, Vm.HEIGHT)
        Log.i(Vm.TAG, "starting the guest, rendering with ${if (gpu) "the GPU" else "software"}")
        val command = mutableListOf("$nativeDir/libnb_run.so", "run", dir.absolutePath, "--boot")
        if (gpu) command += "--gpu"
        command += listOf("--", "/init", "--second-stage")
        // A socket left by a killed supervisor would be mistaken for this one's.
        Vm.glSocket(this).delete()
        GuestFiles.install(this)
        val pb = ProcessBuilder(command)
            .directory(filesDir)
            .redirectErrorStream(true)
            .redirectOutput(File(log, "supervisor.log"))
        GuestShell.environment(this, pb.environment())
        val p = try {
            pb.start()
        } catch (e: Exception) {
            Log.e(Vm.TAG, "cannot start the supervisor", e)
            stopSelf()
            return
        }
        process = p
        if (gpu) Renderer.connect(Vm.glSocket(this))
        val debuggable = applicationInfo.flags and android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE != 0
        AudioOut.connect(File(dir, "run/audio"), logLevels = debuggable)
        ClipSync.connect(this, File(dir, "run/clip"))
        thread(name = "nb-vm-wait") {
            val code = p.waitFor()
            Log.i(Vm.TAG, "supervisor exited with $code")
            if (process === p) {
                process = null
                stopSelf()
            }
        }
    }

    private fun stopGuest() {
        // SIGTERM: the supervisor kills every guest process and exits.
        process?.destroy()
        process = null
        Renderer.disconnect()
        AudioOut.disconnect()
        ClipSync.disconnect()
    }

    override fun onDestroy() {
        stopGuest()
        super.onDestroy()
    }
}
