package org.nestbox.app

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * Card K2: starts the real container `main` through the :vm process, waits
 * until its guest has booted, and stops it. Needs `nb.py guest setup`;
 * takes about a minute.
 */
@RunWith(AndroidJUnit4::class)
class VmServiceTest {
    private val app = InstrumentationRegistry.getInstrumentation().targetContext

    private fun awaitState(state: Int, seconds: Long) {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(seconds)
        while (System.nanoTime() < deadline) {
            if (VmClient.status.value.state == state) return
            Thread.sleep(200)
        }
        throw AssertionError("not ${VmState.name(state)} after $seconds s: ${VmClient.status.value}")
    }

    @Test
    fun startsAndStops() {
        assumeTrue("no guest system installed (nb.py guest setup)", Vm.isInstalled(app))
        val ready = CountDownLatch(1)
        InstrumentationRegistry.getInstrumentation().runOnMainSync {
            VmClient.withService(app, 10_000) { ready.countDown() }
        }
        assertTrue(ready.await(15, TimeUnit.SECONDS))
        if (VmClient.refresh().state != VmState.STOPPED) {
            VmClient.stop()
            awaitState(VmState.STOPPED, 30)
        }

        assertTrue(VmClient.start(Vm.DEFAULT_CONTAINER, gpu = true))
        assertEquals(VmState.STARTING, VmClient.refresh().state)
        awaitState(VmState.RUNNING, 300)
        assertTrue(Vm.isRunning(app))

        VmClient.stop()
        awaitState(VmState.STOPPED, 30)
        val end = VmClient.refresh()
        assertNull(end.error)
        assertEquals(Vm.DEFAULT_CONTAINER, end.containerId)
        // The supervisor is gone with its guest.
        Thread.sleep(500)
        assertTrue(!Vm.isRunning(app))
    }
}
