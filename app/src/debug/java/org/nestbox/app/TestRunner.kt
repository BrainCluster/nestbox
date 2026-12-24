package org.nestbox.app

import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.Bundle
import android.os.IBinder
import java.io.File
import kotlin.concurrent.thread

/**
 * Runs a test program packaged in nativeLibraryDir and stores its output in
 * files/test-out/<id>.out, then writes <id>.exit with the exit code.
 *
 * Extras: "bin" (file name, e.g. libt_pass.so), "args" (space separated),
 * "id" (output file stem).
 */
internal object TestRunner {
    fun run(context: Context, intent: Intent, onDone: () -> Unit) {
        val bin = intent.getStringExtra("bin") ?: return onDone()
        val id = intent.getStringExtra("id") ?: "last"
        val args = intent.getStringExtra("args").orEmpty().split(' ').filter { it.isNotEmpty() }

        val nativeDir = context.applicationInfo.nativeLibraryDir
        val outDir = File(context.filesDir, "test-out").apply { mkdirs() }
        val outFile = File(outDir, "$id.out")
        val exitFile = File(outDir, "$id.exit")
        exitFile.delete()

        thread(name = "nb-test-$id") {
            // A guest booted by the test driver gets the same system files
            // as one started by the app.
            if ("--boot" in args) GuestFiles.install(context)
            val code = try {
                val pb = ProcessBuilder(listOf("$nativeDir/$bin") + args)
                    .directory(context.filesDir)
                    .redirectErrorStream(true)
                    .redirectOutput(outFile)
                GuestShell.environment(context, pb.environment())
                pb.environment()["NB_TARGET_SDK"] = context.applicationInfo.targetSdkVersion.toString()
                pb.start().waitFor()
            } catch (e: Exception) {
                outFile.appendText("\nrunner error: $e\n")
                -1
            }
            exitFile.writeText(code.toString())
            onDone()
        }
    }
}

/**
 * Short tests: `am start -n <pkg>/org.nestbox.app.TestRunnerActivity --es bin ...`.
 * With `--es setclip TEXT` instead, sets the phone's clipboard and closes, like
 * copying in another app and coming back (clipboard test, card X3).
 * With `--es vm START|STOP|SHOT|SENSORS`, passes that action on to the app's own
 * VmService, which is not exported: how tools/nb.py starts a guest in GPU
 * mode on a phone without root (from an activity in front, which Android
 * allows to start a foreground service). `--es vm DISPLAY` opens the
 * guest's screen (DisplayActivity).
 */
class TestRunnerActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        intent.getStringExtra("vm")?.let {
            val action = when (it) {
                "START" -> VmService.ACTION_START
                "STOP" -> VmService.ACTION_STOP
                "SHOT" -> VmService.ACTION_SHOT
                "SENSORS" -> VmService.ACTION_SENSORS
                else -> null
            }
            // The virtual phone (default: main), as nb.py's NB_CONTAINER.
            val container = intent.getStringExtra(VmService.EXTRA_CONTAINER)
            if (action == VmService.ACTION_START) {
                // Slot 0; with the phone already running elsewhere it refuses.
                val start = Intent(this, VmService::class.java).setAction(action)
                container?.let { c -> start.putExtra(VmService.EXTRA_CONTAINER, c) }
                startForegroundService(start)
            } else if (action != null) {
                // To the slot that runs it (card P5).
                VmSlots.sendToAll(this, action, container ?: Vm.DEFAULT_CONTAINER)
            }
            // The guest's screen, also not exported.
            if (it == "DISPLAY") {
                val display = container?.let { c -> DisplayActivity.intent(this, c) } ?: Intent(this, DisplayActivity::class.java)
                startActivity(display.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            }
            finish()
            return
        }
        intent.getStringExtra("setclip")?.let {
            getSystemService(android.content.ClipboardManager::class.java)
                .setPrimaryClip(android.content.ClipData.newPlainText("test", it))
            finish()
            return
        }
        TestRunner.run(applicationContext, intent) {}
        finish()
    }
}

/** Long tests that must survive in the background (spike S4). */
class TestRunnerService : Service() {
    // Programs still running. The service stays in the foreground until the
    // last one ends: a guest booted by one run must keep the app out of the
    // cached state, where Android cuts the app's network access.
    private val active = java.util.concurrent.atomic.AtomicInteger()

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(
            NotificationChannel("nb-test", "Test runner", NotificationManager.IMPORTANCE_LOW)
        )
        val n = Notification.Builder(this, "nb-test")
            .setContentTitle("Nestbox test running")
            .setSmallIcon(android.R.drawable.stat_notify_sync)
            .build()
        if (Build.VERSION.SDK_INT >= 34) {
            startForeground(1, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
        } else {
            startForeground(1, n)
        }
        if (intent != null && intent.getStringExtra("bin") != null) {
            active.incrementAndGet()
            TestRunner.run(applicationContext, intent) {
                if (active.decrementAndGet() == 0) stopSelf()
            }
        } else if (active.get() == 0) {
            stopSelf()
        }
        return START_NOT_STICKY
    }
}
