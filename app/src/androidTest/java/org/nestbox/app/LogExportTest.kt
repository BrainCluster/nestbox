package org.nestbox.app

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.zip.ZipFile

/**
 * Card K7's exit check: the exported zip holds the supervisor's log and
 * the guest's. Boots container `main` if it is not running (about 15 s)
 * and stops it again afterwards.
 */
@RunWith(AndroidJUnit4::class)
class LogExportTest {
    private val app = InstrumentationRegistry.getInstrumentation().targetContext

    private fun awaitState(id: String, state: Int, seconds: Long) {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(seconds)
        while (System.nanoTime() < deadline) {
            if (VmClient.statusOf(id).state == state) return
            Thread.sleep(200)
        }
        throw AssertionError("$id not ${VmState.name(state)} after $seconds s: ${VmClient.slots.value}")
    }

    @Test
    fun zipHoldsSupervisorAndGuestLogs() {
        val id = Vm.DEFAULT_CONTAINER
        assumeTrue("no container main", Vm.isInstalled(app, id))
        val ready = CountDownLatch(1)
        InstrumentationRegistry.getInstrumentation().runOnMainSync {
            VmClient.withService(app, 10_000) { ready.countDown() }
        }
        assertTrue(ready.await(15, TimeUnit.SECONDS))
        val started = VmClient.refresh(id).state == VmState.STOPPED
        if (started) assertEquals(VmClient.Start.STARTED, VmClient.start(id))
        try {
            awaitState(id, VmState.RUNNING, 300)
            val zip = File(app.cacheDir, "log-export-test.zip")
            val names = LogExport.write(app, id, zip.outputStream())
            ZipFile(zip).use { z ->
                fun text(name: String): String {
                    val e = z.getEntry(name) ?: throw AssertionError("$name missing; zip has $names")
                    return z.getInputStream(e).bufferedReader().readText()
                }
                assertTrue(text(LogExport.INFO).contains("Container: $id, running"))
                // The supervisor's own output and what the guest kernel log holds.
                assertTrue(z.getEntry("log/supervisor.log") != null)
                assertTrue("guest kernel log", text("log/kmsg.log").isNotEmpty())
                // The guest's Android log: its system server started.
                val guest = text(LogExport.GUEST_LOGCAT)
                assertTrue("guest logcat: ${guest.take(300)}", guest.contains("SystemServer"))
                assertTrue(text(LogExport.APP_LOGCAT).contains("Nestbox"))
            }
            zip.delete()
        } finally {
            if (started) {
                VmClient.stop(id)
                awaitState(id, VmState.STOPPED, 30)
            }
        }
    }
}
