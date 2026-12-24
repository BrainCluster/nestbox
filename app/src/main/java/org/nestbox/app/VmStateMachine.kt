package org.nestbox.app

/** Values of `VmStatus.state` (docs/specs/host-ipc.md section 3). */
object VmState {
    const val STOPPED = 0
    const val STARTING = 1
    const val RUNNING = 2
    const val STOPPING = 3

    fun name(state: Int) = when (state) {
        STOPPED -> "stopped"
        STARTING -> "starting"
        RUNNING -> "running"
        STOPPING -> "stopping"
        else -> "state $state"
    }
}

/**
 * The guest's lifecycle as the `:vm` process sees it: Stopped → Starting →
 * Running → Stopping → Stopped. Pure: no Android classes, so it is
 * unit-tested on the build machine. Every event returns true if it changed
 * the status; events that do not apply in the current state are ignored.
 */
class VmStateMachine {
    data class Status(
        val state: Int = VmState.STOPPED,
        val containerId: String? = null,
        val gpu: Boolean = false,
        val error: String? = null,
        val width: Int = 0,
        val height: Int = 0,
        /**
         * The host renderer draws this guest's frames, on the phone's GPU or
         * on SwiftShader's CPU. The display hands it its Surface then; a
         * guest below Android 8 with GPU rendering off draws into the
         * framebuffer itself instead.
         */
        val rendered: Boolean = false,
    )

    var status = Status()
        private set

    companion object {
        /**
         * [containerId]'s status among the slots' (card P5): its slot's while
         * it runs; else stopped, with the error of its last run if that
         * failed and its slot has not run another phone since.
         */
        fun statusOf(slots: List<Status>, containerId: String): Status =
            slots.firstOrNull { it.containerId == containerId && it.state != VmState.STOPPED }
                ?: slots.firstOrNull { it.containerId == containerId && it.error != null }
                ?: Status(containerId = containerId)
    }

    /** The user asked to start [containerId]. */
    fun start(containerId: String, gpu: Boolean, width: Int, height: Int): Boolean {
        if (status.state != VmState.STOPPED) return false
        status = Status(VmState.STARTING, containerId, gpu, null, width, height)
        return true
    }

    /** The supervisor could not be started at all. */
    fun failedToStart(reason: String): Boolean {
        if (status.state != VmState.STARTING) return false
        status = Status(VmState.STOPPED, status.containerId, error = reason)
        return true
    }

    /** The phone cannot run the GPU renderer: this start renders in software. */
    fun renderInSoftware(rendered: Boolean = false): Boolean {
        if (status.state != VmState.STARTING || !status.gpu) return false
        status = status.copy(gpu = false, rendered = rendered)
        return true
    }

    /**
     * How this start draws: [onGpu] the phone's GPU, else SwiftShader's CPU
     * when [rendered], else the guest's own software renderer. The display
     * attaches its Surface to the renderer in both of the first two cases.
     */
    fun drawing(onGpu: Boolean, rendered: Boolean): Boolean {
        if (status.state != VmState.STARTING) return false
        status = status.copy(gpu = onGpu, rendered = rendered)
        return true
    }

    /** The guest reports `sys.boot_completed`. */
    fun booted(): Boolean {
        if (status.state != VmState.STARTING) return false
        status = status.copy(state = VmState.RUNNING)
        return true
    }

    /** The user asked to stop. */
    fun stop(): Boolean {
        if (status.state != VmState.STARTING && status.state != VmState.RUNNING) return false
        status = status.copy(state = VmState.STOPPING)
        return true
    }

    /**
     * The supervisor exited with [exitCode]. After a stop request that is
     * the expected end; otherwise the guest died and [Status.error] says so.
     */
    fun exited(exitCode: Int): Boolean {
        val s = status.state
        if (s == VmState.STOPPED) return false
        val error = if (s == VmState.STOPPING) {
            null
        } else {
            "The guest system stopped by itself (supervisor exit code $exitCode). Its logs are in the container's log folder."
        }
        status = Status(VmState.STOPPED, status.containerId, error = error)
        return true
    }
}
