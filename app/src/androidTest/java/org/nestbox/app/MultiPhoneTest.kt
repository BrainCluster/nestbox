package org.nestbox.app

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * Card P5: two virtual phones run at the same time, each in its own slot
 * (VmSlots), and one stops while the other keeps running. The phones are
 * the argument `phones` (two container ids, comma-separated; default
 * `main,android-5-1-1`), both installed and stopped. Boots both: a few
 * minutes.
 */
@RunWith(AndroidJUnit4::class)
class MultiPhoneTest {
    private val app = InstrumentationRegistry.getInstrumentation().targetContext

    private fun awaitState(id: String, state: Int, seconds: Long) {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(seconds)
        while (System.nanoTime() < deadline) {
            if (VmClient.statusOf(id).state == state) return
            Thread.sleep(200)
        }
        throw AssertionError("$id not ${VmState.name(state)} after $seconds s: ${VmClient.slots.value}")
    }

    private fun sdk(id: String) =
        GuestShell.run(app, listOf("/system/bin/getprop", "ro.build.version.sdk"), 30, id).output.trim()

    @Test
    fun twoPhonesRunAtOnce() {
        val phones = (InstrumentationRegistry.getArguments().getString("phones") ?: "main,android-5-1-1").split(',')
        assumeTrue("two phones", phones.size == 2)
        val (a, b) = phones
        assumeTrue("$a and $b installed", Vm.isInstalled(app, a) && Vm.isInstalled(app, b))
        val ready = CountDownLatch(1)
        InstrumentationRegistry.getInstrumentation().runOnMainSync {
            VmClient.withService(app, 10_000) { ready.countDown() }
        }
        assertTrue(ready.await(15, TimeUnit.SECONDS))
        VmClient.refresh()
        assumeTrue("$a and $b stopped", VmClient.statusOf(a).state == VmState.STOPPED && VmClient.statusOf(b).state == VmState.STOPPED)
        val gpu = { id: String -> Library.settings(Vm.containerDir(app, id)).gpu }
        try {
            assertEquals(VmClient.Start.STARTED, VmClient.start(a, gpu(a)))
            // Never twice.
            assertEquals(VmClient.Start.ALREADY_RUNNING, VmClient.start(a, gpu(a)))
            assertEquals(VmClient.Start.STARTED, VmClient.start(b, gpu(b)))
            val slotA = VmClient.slotOf(a)!!
            val slotB = VmClient.slotOf(b)!!
            assertNotEquals(slotA, slotB)
            awaitState(a, VmState.RUNNING, 300)
            awaitState(b, VmState.RUNNING, 300)
            assertTrue(Vm.isRunning(app, a) && Vm.isRunning(app, b))

            // Each phone is its own system.
            val sdkA = sdk(a)
            val sdkB = sdk(b)
            assertEquals(Library.containerApi(Vm.containerDir(app, a)).toString(), sdkA)
            assertEquals(Library.containerApi(Vm.containerDir(app, b)).toString(), sdkB)

            // Neither is deleted while it runs, from any process.
            assertTrue(ContainerLock.inUse(app, a) && ContainerLock.inUse(app, b))
            assertFalse(VmClient.deleteContainer(a))

            // Stats count each phone's own processes.
            val statsA = VmStats.sample(app, slotA)
            val statsB = VmStats.sample(app, slotB)
            assertTrue("processes of $a", statsA.guest.size > 5)
            assertTrue("processes of $b", statsB.guest.size > 5)
            for (s in listOf(statsA, statsB)) {
                println("stats: ${s.guest.size} processes, ${s.guestMemKb} KB; ${s.service}, seen in /proc: ${java.io.File("/proc/${s.service?.pid}").exists()}")
            }
            assertTrue("memory", statsA.guestMemKb > 0 && statsB.guestMemKb > 0 && statsA.service!!.memKb > 0)
            assertTrue("no process in both", statsA.guest.map { it.pid }.intersect(statsB.guest.map { it.pid }.toSet()).isEmpty())

            // One stops; the other keeps running.
            VmClient.stop(a)
            awaitState(a, VmState.STOPPED, 30)
            assertEquals(VmState.RUNNING, VmClient.refresh(b).state)
            assertEquals(sdkB, sdk(b))
            Thread.sleep(500)
            assertFalse(Vm.isRunning(app, a))
            assertFalse(ContainerLock.inUse(app, a))
        } finally {
            for (id in phones) {
                if (VmClient.refresh(id).state != VmState.STOPPED) {
                    VmClient.stop(id)
                    awaitState(id, VmState.STOPPED, 30)
                }
            }
        }
        assertFalse(ContainerLock.inUse(app, b))
    }
}
