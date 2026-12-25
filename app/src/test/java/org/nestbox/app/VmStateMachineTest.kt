package org.nestbox.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class VmStateMachineTest {
    @Test
    fun aWholeRun() {
        val m = VmStateMachine()
        assertEquals(VmState.STOPPED, m.status.state)
        assertTrue(m.start("main", true, 720, 1280))
        assertEquals(VmStateMachine.Status(VmState.STARTING, "main", true, null, 720, 1280), m.status)
        assertTrue(m.booted())
        assertEquals(VmState.RUNNING, m.status.state)
        assertTrue(m.stop())
        assertEquals(VmState.STOPPING, m.status.state)
        assertTrue(m.exited(0))
        assertEquals(VmStateMachine.Status(VmState.STOPPED, "main"), m.status)
    }

    @Test
    fun stopWhileStarting() {
        val m = VmStateMachine()
        m.start("a", false, 1, 1)
        assertTrue(m.stop())
        assertFalse(m.booted()) // a boot report that arrives late changes nothing
        assertTrue(m.exited(143))
        assertNull(m.status.error)
    }

    @Test
    fun aGuestThatDiesLeavesAnError() {
        val m = VmStateMachine()
        m.start("a", false, 1, 1)
        m.booted()
        assertTrue(m.exited(1))
        assertEquals(VmState.STOPPED, m.status.state)
        assertNotNull(m.status.error)
        assertEquals("a", m.status.containerId)
        // The next start clears it.
        assertTrue(m.start("b", true, 2, 2))
        assertNull(m.status.error)
    }

    @Test
    fun softwareFallback() {
        val m = VmStateMachine()
        m.start("a", true, 1, 1)
        assertTrue(m.renderInSoftware())
        assertFalse(m.status.gpu)
        assertFalse(m.renderInSoftware())
        m.booted()
        assertFalse(m.renderInSoftware())
    }

    @Test
    fun drawing() {
        val m = VmStateMachine()
        m.start("a", true, 1, 1)
        assertTrue(m.drawing(onGpu = true, rendered = true))
        assertTrue(m.status.gpu)
        assertTrue(m.status.rendered)
        // The guest draws into the framebuffer itself: no Surface for the display.
        assertTrue(m.drawing(onGpu = false, rendered = false))
        assertFalse(m.status.gpu)
        assertFalse(m.status.rendered)
        // SwiftShader on the CPU: the host still draws, so the display attaches.
        assertTrue(m.drawing(onGpu = false, rendered = true))
        assertFalse(m.status.gpu)
        assertTrue(m.status.rendered)
        m.booted()
        assertFalse(m.drawing(onGpu = true, rendered = true))
    }

    @Test
    fun failedStart() {
        val m = VmStateMachine()
        m.start("a", false, 1, 1)
        assertTrue(m.failedToStart("no supervisor"))
        assertEquals(VmStateMachine.Status(VmState.STOPPED, "a", error = "no supervisor"), m.status)
    }

    @Test
    fun eventsThatDoNotApplyAreIgnored() {
        val m = VmStateMachine()
        assertFalse(m.booted())
        assertFalse(m.stop())
        assertFalse(m.exited(0))
        assertFalse(m.failedToStart("x"))
        m.start("a", false, 1, 1)
        assertFalse(m.start("b", false, 1, 1)) // one container at a time
        assertEquals("a", m.status.containerId)
        m.booted()
        assertFalse(m.booted())
        m.stop()
        assertFalse(m.stop())
    }

    @Test
    fun aPhonesStatusAmongTheSlots() {
        val work = VmStateMachine.Status(VmState.RUNNING, "work", gpu = true)
        val failed = VmStateMachine.Status(VmState.STOPPED, "old", error = "It broke.")
        val stopped = VmStateMachine.Status(VmState.STOPPED, "main")
        val slots = listOf(stopped, work, failed)
        assertEquals(work, VmStateMachine.statusOf(slots, "work"))
        // A failed run stays until its slot runs another phone.
        assertEquals("It broke.", VmStateMachine.statusOf(slots, "old").error)
        // A phone that stopped normally, or never ran: stopped, no error.
        assertEquals(VmStateMachine.Status(containerId = "main"), VmStateMachine.statusOf(slots, "main"))
        assertEquals(VmStateMachine.Status(containerId = "new"), VmStateMachine.statusOf(slots, "new"))
        // Running again in another slot wins over the old failure.
        val again = VmStateMachine.Status(VmState.STARTING, "old")
        assertEquals(again, VmStateMachine.statusOf(listOf(failed, again), "old"))
    }
}
