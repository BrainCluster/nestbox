package org.nestbox.app

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class VmSlotWaitTest {
    private fun status(id: String?, state: Int = VmState.RUNNING) = VmStateMachine.Status(state, id)

    @Test
    fun aContainerInSlotOneDoesNotWaitForTheOtherSlots() {
        val slots = listOf(status("main"), status("work"), status(null, VmState.STOPPED))
        // Slot 0 answered, slot 1 (the container's) answered, slot 2 is dead.
        assertTrue(displayReady("work", listOf(true, true, false), slots))
        // Only slot 0 answered: the container may be in a slot still silent.
        assertFalse(displayReady("work", listOf(true, false, false), slots))
        // Slot 1 answered but the container is in slot 2: wait for it.
        assertFalse(displayReady("other", listOf(true, true, false), slots))
    }

    @Test
    fun aContainerInSlotTwoWaitsForSlotTwo() {
        val slots = listOf(status(null, VmState.STOPPED), status(null, VmState.STOPPED), status("two"))
        assertFalse(displayReady("two", listOf(true, true, false), slots))
        assertTrue(displayReady("two", listOf(true, false, true), slots))
    }

    @Test
    fun everySlotAnsweringIsEnough() {
        val slots = listOf(status(null, VmState.STOPPED), status(null, VmState.STOPPED), status(null, VmState.STOPPED))
        // The phone is not running at all: all slots have answered.
        assertTrue(displayReady("gone", listOf(true, true, true), slots))
        // With no container named (the test driver's display) every slot has to answer.
        assertFalse(displayReady(null, listOf(true, true, false), listOf(status("a"), status(null, VmState.STOPPED), status(null, VmState.STOPPED))))
        assertTrue(displayReady(null, listOf(true, true, true), slots))
    }

    @Test
    fun aStoppedRunInTheSameSlotDoesNotCount() {
        // The container ran in slot 1 before and stopped: its slot is not running it now.
        val slots = listOf(status("main"), status("work", VmState.STOPPED), status(null, VmState.STOPPED))
        assertFalse(displayReady("work", listOf(true, true, false), slots))
    }
}
