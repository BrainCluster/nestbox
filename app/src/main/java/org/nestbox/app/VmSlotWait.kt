package org.nestbox.app

/**
 * Whether the display may go on waiting for the services: the slot that runs
 * [containerId] has answered, or every slot has. Pure, for the unit test.
 *
 * [connected] is each slot's service connection; [slots] each slot's last
 * status. A slot that has not answered yet has no status to trust, so a
 * container that is not named by any connected slot keeps waiting (until the
 * caller's timeout) while a slot is still silent: it may be the one running
 * the container, in slot 1 or 2. With no [containerId] (the test driver's
 * display, which shows the first running phone) every slot has to answer.
 */
fun displayReady(containerId: String?, connected: List<Boolean>, slots: List<VmStateMachine.Status>): Boolean {
    if (connected.all { it }) return true
    if (containerId == null) return false
    val slot = slots.indexOfFirst { it.containerId == containerId && it.state != VmState.STOPPED }
    return slot >= 0 && connected.getOrElse(slot) { false }
}
