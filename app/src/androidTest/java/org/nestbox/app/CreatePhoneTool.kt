package org.nestbox.app

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * Not a check: makes a virtual phone from the PC and keeps it, as the home
 * screen's "New virtual phone" dialog does (the phone's own screen when the
 * guest can have it). Arguments `rom_id` (an installed ROM) and `name`:
 *
 *     nb.py instrument --class org.nestbox.app.CreatePhoneTool \
 *         --arg rom_id=nbox-4-4-arm --arg "name='Android 4.4.4'"
 *
 * (The phone's shell reads the arguments again: quote a name with spaces.)
 *
 * With `replace` (a virtual phone's id) it first deletes that phone through
 * the app, as its settings' delete does (its shared folder stays).
 *
 * Without `rom_id` it does nothing, so a run of all instrumentation tests
 * makes no phones.
 */
@RunWith(AndroidJUnit4::class)
class CreatePhoneTool {
    private val app = InstrumentationRegistry.getInstrumentation().targetContext

    @Test
    fun create() {
        val args = InstrumentationRegistry.getArguments()
        val romId = args.getString("rom_id") ?: return
        val rom = Library.roms(app.filesDir).firstOrNull { it.id == romId }
        assertNotNull("ROM $romId is not installed", rom)
        val name = args.getString("name") ?: rom!!.name
        val ready = CountDownLatch(1)
        InstrumentationRegistry.getInstrumentation().runOnMainSync {
            VmClient.withService(app, 10_000) { ready.countDown() }
        }
        assertTrue(ready.await(15, TimeUnit.SECONDS))
        args.getString("replace")?.let { old ->
            if (Library.containers(app.filesDir).any { it.id == old }) {
                assertTrue("$old is running or a job is", VmClient.deleteContainer(old))
                awaitJob()
                println("deleted $old")
            }
        }
        val before = Library.containers(app.filesDir).map { it.id }.toSet()
        val screen = Library.Screen.host(app) ?: Library.Screen.DEFAULT
        assertTrue("another job is running", VmClient.createContainer(romId, name, screen))
        awaitJob()
        val c = Library.containers(app.filesDir).single { it.id !in before }
        println("created ${c.id}: ${c.name} from ${c.romId}, ${screen.width}x${screen.height}@${screen.dpi}")
    }

    private fun awaitJob() {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(180)
        Thread.sleep(300)
        while (VmClient.job.value.state == VmJobs.RUNNING && System.nanoTime() < deadline) {
            Thread.sleep(200)
        }
        val job = VmClient.job.value
        assertEquals(job.message, VmJobs.DONE, job.state)
    }
}
