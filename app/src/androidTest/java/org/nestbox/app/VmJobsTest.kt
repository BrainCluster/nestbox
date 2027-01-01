package org.nestbox.app

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * Cards K4 and K5 against the real :vm process and files: makes a virtual
 * phone from an installed ROM (`nb.py rom pack --push`, then import it),
 * boots it, and deletes it again, checking that the delete leaves the
 * phone's shared folder alone. About a minute. Uses the ROM given as the
 * argument `rom_id` (`nb.py rom test`), else the first installed one.
 */
@RunWith(AndroidJUnit4::class)
class VmJobsTest {
    private val app = InstrumentationRegistry.getInstrumentation().targetContext

    private fun awaitJobEnd(seconds: Long): VmClient.Job {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(seconds)
        Thread.sleep(300)
        while (System.nanoTime() < deadline) {
            val j = VmClient.job.value
            if (j.state != VmJobs.RUNNING) return j
            Thread.sleep(200)
        }
        throw AssertionError("job still running after $seconds s: ${VmClient.job.value}")
    }

    private fun awaitState(id: String, state: Int, seconds: Long) {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(seconds)
        while (System.nanoTime() < deadline) {
            if (VmClient.statusOf(id).state == state) return
            Thread.sleep(200)
        }
        throw AssertionError("$id not ${VmState.name(state)} after $seconds s: ${VmClient.slots.value}")
    }

    private fun guest(id: String, command: String): String =
        GuestShell.run(app, listOf("/system/bin/sh", "-c", command), 20, id).output

    /** The pid of the guest's system_server; null when it does not run. Old `ps` takes no -A. */
    private fun systemServer(id: String): String? =
        guest(id, "ps -A 2>/dev/null | grep system_server || ps | grep system_server").lineSequence()
            .firstOrNull { it.trim().endsWith("system_server") }?.trim()?.split(Regex("\\s+"))?.get(1)

    /**
     * The first boot goes on after `sys.boot_completed`: the image's setup
     * app runs then. In 0.7.2 it crashed Android 11 to 13 every time, and
     * each round reported a completed boot.
     */
    private fun assertStaysUp(id: String) {
        Thread.sleep(5_000)
        val first = systemServer(id)
        assertTrue("system_server runs", first != null)
        Thread.sleep(25_000)
        assertEquals("Android did not restart", first, systemServer(id))
        assertEquals("the setup is done", "1", guest(id, "settings get global device_provisioned").trim())
    }

    @Test
    fun createBootDelete() {
        val wanted = InstrumentationRegistry.getArguments().getString("rom_id")
        val rom = Library.roms(app.filesDir).firstOrNull { wanted == null || it.id == wanted }
        assumeTrue("no ROM installed", rom != null)
        val ready = CountDownLatch(1)
        InstrumentationRegistry.getInstrumentation().runOnMainSync {
            VmClient.withService(app, 10_000) { ready.countDown() }
        }
        assertTrue(ready.await(15, TimeUnit.SECONDS))
        val before = Library.containers(app.filesDir).map { it.id }.toSet()

        assertTrue(VmClient.createContainer(rom!!.id, "Jobs test"))
        assertFalse("one job at a time", VmClient.createContainer(rom.id, "Second"))
        val created = awaitJobEnd(120)
        assertEquals(created.message, VmJobs.DONE, created.state)
        val c = Library.containers(app.filesDir).single { it.id !in before }
        assertEquals("Jobs test", c.name)
        assertEquals(rom.id, c.romId)
        // It keeps a copy of its ROM's manifest, the profile it boots with
        // (card E0).
        val dir = Vm.containerDir(app, c.id)
        val romJson = File(File(Library.romsDir(app.filesDir), rom.id), "rom.json")
        assertEquals(romJson.readText(), File(dir, "rom.json").readText())

        // It boots, with the shared folder linked in.
        assertEquals(VmClient.Start.STARTED, VmClient.start(c.id))
        awaitState(c.id, VmState.RUNNING, 300)
        assertStaysUp(c.id)
        assertFalse("a running phone is not deleted", VmClient.deleteContainer(c.id))
        VmClient.stop(c.id)
        awaitState(c.id, VmState.STOPPED, 30)
        // The kernel command line came from the ROM's boot properties: the
        // same as before E0 for an Android 7.1 emulator profile.
        val words = File(dir, "cmdline").readText().split(Regex("\\s+")).filter { it.isNotEmpty() }
        for (w in listOf("androidboot.hardware=ranchu", "androidboot.selinux=permissive", "qemu=1")) {
            assertTrue("$w in $words", w in words)
        }

        val shared = GuestFiles.sharedDir(app)!!
        val keep = File(shared, "nb-jobs-test-keep.txt").apply { writeText("keep me") }
        val link = File(Vm.containerDir(app, c.id), "root/data/media/0/Shared")
        assertTrue("the shared folder is linked", java.nio.file.Files.isSymbolicLink(link.toPath()))

        assertTrue(VmClient.deleteContainer(c.id))
        val deleted = awaitJobEnd(120)
        assertEquals(deleted.message, VmJobs.DONE, deleted.state)
        assertFalse(Vm.containerDir(app, c.id).exists())
        assertEquals("keep me", keep.readText())
        keep.delete()
    }
}
