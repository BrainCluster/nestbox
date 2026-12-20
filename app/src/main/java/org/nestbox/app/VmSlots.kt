package org.nestbox.app

import android.content.Context
import android.content.Intent

/**
 * Virtual phones that run at the same time (card P5, host-ipc.md section
 * 2): each runs in a slot, a [VmService] in a process of its own, with its
 * own renderer, sound and clipboard, which are one per process. Slot 0 is
 * [VmService] in `:vm`, which also runs the jobs (ROMs, creating and
 * deleting phones); slot n is `VmService<n>` in `:vm<n>`.
 */
object VmSlots {
    const val COUNT = 3

    fun serviceClass(slot: Int): Class<out VmService> = when (slot) {
        0 -> VmService::class.java
        1 -> VmService1::class.java
        2 -> VmService2::class.java
        else -> throw IllegalArgumentException("no slot $slot")
    }

    /** The slot's process name after the package name. */
    fun process(slot: Int) = if (slot == 0) ":vm" else ":vm$slot"

    /**
     * Sends [action] about [containerId] to every slot; only the one running
     * it acts on it (STOP, SHOT). For the PC-side driver, which does not know
     * which slot that is.
     */
    fun sendToAll(context: Context, action: String, containerId: String) {
        for (slot in 0 until COUNT) {
            context.startForegroundService(
                Intent(context, serviceClass(slot)).setAction(action).putExtra(VmService.EXTRA_CONTAINER, containerId),
            )
        }
    }
}

/** Slot 1 (VmSlots). */
class VmService1 : VmService() {
    override val slot: Int get() = 1
}

/** Slot 2 (VmSlots). */
class VmService2 : VmService() {
    override val slot: Int get() = 2
}
