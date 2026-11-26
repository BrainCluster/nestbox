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
}
