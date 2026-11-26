package org.nestbox.app

import android.content.ComponentName
import android.content.Context
import android.content.ServiceConnection
import android.content.pm.PackageManager
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import org.nestbox.app.ipc.IPrivilegedShell
import rikka.shizuku.Shizuku
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlin.system.exitProcess

/**
 * Card K6: shell commands with more rights than the app has, for the phone
 * check (reading and lifting the phantom-process limit). Only run when the
 * user asks for it: `su` makes the root manager ask the user, and Shizuku
 * asks for its own permission.
 */
interface PrivilegedShell {
    data class Result(val exit: Int, val output: String)

    /** Blocks; call off the main thread. */
    fun run(command: String): Result
}

/** `su -c`, as offered by Magisk and similar root managers. */
object RootShell : PrivilegedShell {
    private val places = listOf("/system/bin/su", "/system/xbin/su", "/sbin/su", "/debug_ramdisk/su", "/su/bin/su")

    /** A `su` binary exists. Whether the user lets the app use it is asked on first use. */
    fun available() = places.any { File(it).exists() }

    override fun run(command: String): PrivilegedShell.Result {
        val p = ProcessBuilder("su", "-c", command).redirectErrorStream(true).start()
        p.outputStream.close()
        val out = StringBuilder()
        val reader = Thread { out.append(p.inputStream.bufferedReader().readText()) }.apply { start() }
        // The root manager may be waiting for the user to answer.
        if (!p.waitFor(60, TimeUnit.SECONDS)) {
            p.destroyForcibly()
            return PrivilegedShell.Result(-1, "no answer from su")
        }
        reader.join(5000)
        return PrivilegedShell.Result(p.exitValue(), out.toString())
    }
}

/**
 * Shizuku (shizuku.rikka.app): runs [ShizukuShellService] as the `shell`
 * user, the same rights as `adb shell`.
 */
object ShizukuShell : PrivilegedShell {
    const val PACKAGE = "moe.shizuku.privileged.api"

    enum class State { NOT_INSTALLED, NOT_RUNNING, NO_PERMISSION, READY }

    fun state(context: Context): State {
        val installed = try {
            context.packageManager.getPackageInfo(PACKAGE, 0)
            true
        } catch (_: PackageManager.NameNotFoundException) {
            false
        }
        if (!installed) return State.NOT_INSTALLED
        if (!Shizuku.pingBinder() || Shizuku.isPreV11()) return State.NOT_RUNNING
        return if (Shizuku.checkSelfPermission() == PackageManager.PERMISSION_GRANTED) State.READY else State.NO_PERMISSION
    }

    /** Asks for Shizuku's permission; [done] gets the answer on the main thread. */
    fun requestPermission(done: (Boolean) -> Unit) {
        val code = 6
        val listener = object : Shizuku.OnRequestPermissionResultListener {
            override fun onRequestPermissionResult(requestCode: Int, grantResult: Int) {
                if (requestCode != code) return
                Shizuku.removeRequestPermissionResultListener(this)
                done(grantResult == PackageManager.PERMISSION_GRANTED)
            }
        }
        Shizuku.addRequestPermissionResultListener(listener)
        Shizuku.requestPermission(code)
    }

    private fun args(context: Context) = Shizuku.UserServiceArgs(
        ComponentName(context.packageName, ShizukuShellService::class.java.name),
    ).daemon(false).processNameSuffix("shizuku").version(1)

    @Volatile private var service: IPrivilegedShell? = null
    private var appContext: Context? = null

    private val connection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName?, binder: IBinder?) {
            service = binder?.takeIf { it.pingBinder() }?.let { IPrivilegedShell.Stub.asInterface(it) }
            synchronized(this@ShizukuShell) { latch?.countDown() }
        }

        override fun onServiceDisconnected(name: ComponentName?) {
            service = null
        }
    }
    private var latch: CountDownLatch? = null

    /** Needs [State.READY]. Blocks until the service is up; off the main thread. */
    fun connect(context: Context): Boolean {
        if (service != null) return true
        val l = CountDownLatch(1)
        synchronized(this) { latch = l }
        appContext = context.applicationContext
        Handler(Looper.getMainLooper()).post { Shizuku.bindUserService(args(context), connection) }
        l.await(15, TimeUnit.SECONDS)
        return service != null
    }

    override fun run(command: String): PrivilegedShell.Result {
        val s = service ?: return PrivilegedShell.Result(-1, "Shizuku is not connected")
        val text = s.run(command)
        val exit = text.substringBefore('\n').toIntOrNull() ?: -1
        return PrivilegedShell.Result(exit, text.substringAfter('\n', ""))
    }

    /** Ends the service process again. */
    fun disconnect() {
        val ctx = appContext ?: return
        if (service == null) return
        service = null
        Handler(Looper.getMainLooper()).post {
            try {
                Shizuku.unbindUserService(args(ctx), connection, true)
            } catch (_: Exception) {
            }
        }
    }
}

/** Runs in a process Shizuku starts as the `shell` user; not an Android service. */
class ShizukuShellService : IPrivilegedShell.Stub() {
    override fun destroy() {
        exitProcess(0)
    }

    override fun run(command: String): String {
        val p = ProcessBuilder("sh", "-c", command).redirectErrorStream(true).start()
        p.outputStream.close()
        val out = p.inputStream.bufferedReader().readText()
        val exit = if (p.waitFor(30, TimeUnit.SECONDS)) p.exitValue() else { p.destroyForcibly(); -1 }
        return "$exit\n$out"
    }
}
