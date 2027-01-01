package org.nestbox.app

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.os.RemoteException
import android.util.Log
import android.view.Surface
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import org.nestbox.app.ipc.IVmCallback
import org.nestbox.app.ipc.IVmService
import org.nestbox.app.ipc.JobStatus
import org.nestbox.app.ipc.VmStatus

/**
 * The UI process's handle on the slots' processes (docs/specs/host-ipc.md
 * section 6, [VmSlots]). Binds every slot's [VmService] once, for as long as
 * the UI process lives, and mirrors their statuses in [slots]. A virtual
 * phone is addressed by its container id; the client knows which slot runs
 * it. Calls are synchronous binder calls, all short; none of them waits for
 * the guest.
 */
object VmClient {
    private val _slots = MutableStateFlow(List(VmSlots.COUNT) { VmStateMachine.Status() })

    /** Each slot's guest, as its process last reported it, by slot. */
    val slots: StateFlow<List<VmStateMachine.Status>> = _slots

    /** A job of slot 0's process ([VmJobs]), as last reported. */
    data class Job(
        val kind: Int = VmJobs.NONE,
        val state: Int = VmJobs.IDLE,
        val target: String? = null,
        val done: Long = 0,
        val total: Long = 0,
        val message: String? = null,
    )

    private val _job = MutableStateFlow(Job())
    val job: StateFlow<Job> = _job

    fun fromParcel(j: JobStatus) = Job(j.kind, j.state, j.target, j.done, j.total, j.message)

    fun fromParcel(s: VmStatus) =
        VmStateMachine.Status(s.state, s.containerId, s.gpu, s.error, s.width, s.height, s.rendered)

    /** What [start] did. */
    enum class Start { STARTED, ALREADY_RUNNING, NO_SLOT, FAILED }

    private var bound = false
    /** The UI process's application context, for messages resolved after a service dies. */
    private var appContext: Context? = null
    private val main = Handler(Looper.getMainLooper())

    /** A caller waiting for a service: [ready] is asked again on every answer; then [block] runs once. */
    private class Waiter(val ready: () -> Boolean, val block: () -> Unit)

    private val waiting = ArrayList<Waiter>()

    private class Slot(val index: Int) : ServiceConnection {
        @Volatile
        var service: IVmService? = null

        val callback = object : IVmCallback.Stub() {
            override fun onStatus(status: VmStatus) {
                set(index, fromParcel(status))
                wake()
            }

            override fun onJob(job: JobStatus) {
                if (index == 0) _job.value = fromParcel(job)
            }
        }

        override fun onServiceConnected(name: ComponentName?, binder: IBinder) {
            val s = IVmService.Stub.asInterface(binder)
            service = s
            try {
                s.addCallback(callback)
                // The callback's first onStatus is one-way and may still be
                // on its way; ask now, so that a waiter can tell at once
                // whether this is the slot it is waiting for.
                set(index, fromParcel(s.status()))
            } catch (e: RemoteException) {
                Log.w(Vm.TAG, "vm service $index: $e")
            }
            wake()
        }

        override fun onServiceDisconnected(name: ComponentName?) {
            // The slot's process died; the binding brings it back.
            service = null
            val last = _slots.value[index]
            if (last.state != VmState.STOPPED) {
                val error = appContext?.let {
                    AppLanguageStore.wrap(it).getString(R.string.vm_process_ended)
                }
                set(index, VmStateMachine.Status(VmState.STOPPED, last.containerId, error = error))
            }
        }
    }

    private val connections = List(VmSlots.COUNT) { Slot(it) }

    private fun set(index: Int, s: VmStateMachine.Status) {
        synchronized(_slots) {
            _slots.value = _slots.value.toMutableList().also { it[index] = s }
        }
    }

    /** Asks every waiter whether it can go on now; those that can run once, on the main thread. */
    private fun wake() {
        val due = synchronized(waiting) {
            waiting.filter { it.ready() }.also { waiting.removeAll(it) }
        }
        for (w in due) main.post { w.block() }
    }

    /** Binds every slot if not yet bound. Main thread. */
    fun bind(context: Context) {
        if (bound) return
        bound = true
        val app = context.applicationContext
        appContext = app
        // Important: the slots count as much as this process does. While the
        // app is on the screen they are in the phone's top-app group, and a
        // guest started then stays in it (host-ipc.md section 2); without,
        // they were in the foreground group, which many phones keep off the
        // fastest cores or at lower clocks. And a phone short of memory
        // does not end the guest before the app that shows it.
        val flags = Context.BIND_AUTO_CREATE or Context.BIND_IMPORTANT
        for (c in connections) {
            app.bindService(Intent(app, VmSlots.serviceClass(c.index)), c, flags)
        }
    }

    /**
     * Runs [block] on the main thread once the slot that runs [containerId]
     * has answered, or when every slot has, or after [timeoutMs] with what
     * there is; with slot 0's service, or null.
     *
     * Waiting for slot 0 alone is not enough: the phone may run in slot 1 or
     * 2, whose status is unknown until it answers, and waiting for every
     * slot can sit out the timeout when the system left one dead (seen on
     * HyperOS after the UI process was restarted). With a null [containerId]
     * (the test driver's display, which shows the first running phone),
     * every slot answers first.
     */
    fun withService(
        context: Context, timeoutMs: Long = 3000, containerId: String? = null, block: (IVmService?) -> Unit,
    ) {
        bind(context)
        val connected = connections.map { it.service != null }
        if (displayReady(containerId, connected, _slots.value)) {
            main.post { block(connections[0].service) }
            return
        }
        var done = false
        val once = {
            main.post {
                if (!done) {
                    done = true
                    block(connections[0].service)
                }
            }
            Unit
        }
        val waiter = Waiter({ displayReady(containerId, connections.map { it.service != null }, _slots.value) }, once)
        synchronized(waiting) { waiting.add(waiter) }
        wake()  // a slot may have answered since the check above
        main.postDelayed({
            synchronized(waiting) { waiting.remove(waiter) }
            once()
        }, timeoutMs)
    }

    private inline fun <T> call(slot: Int?, default: T, f: (IVmService) -> T): T {
        val s = slot?.let { connections[it].service } ?: return default
        return try {
            f(s)
        } catch (e: RemoteException) {
            Log.w(Vm.TAG, "vm service call failed: $e")
            default
        }
    }

    /** The slot running [containerId] (starting, running or stopping), if any. */
    fun slotOf(containerId: String): Int? =
        _slots.value.indexOfFirst { it.containerId == containerId && it.state != VmState.STOPPED }.takeIf { it >= 0 }

    /**
     * [containerId]'s status: its slot's while it runs; else stopped, with
     * the error of its last run if that failed and no other phone has run in
     * its slot since.
     */
    fun statusOf(containerId: String): VmStateMachine.Status = statusOf(_slots.value, containerId)

    fun statusOf(slots: List<VmStateMachine.Status>, containerId: String): VmStateMachine.Status =
        VmStateMachine.statusOf(slots, containerId)

    /**
     * Asks every slot for its status now, rather than waiting for the
     * callbacks (which are one-way and may still be on their way).
     */
    fun refresh(): List<VmStateMachine.Status> {
        for (c in connections) {
            val s = call(c.index, null) { it.status() } ?: continue
            set(c.index, fromParcel(s))
        }
        return _slots.value
    }

    /** [refresh], then [containerId]'s status. */
    fun refresh(containerId: String): VmStateMachine.Status = statusOf(refresh(), containerId)

    /** Starts [containerId] in a free slot. */
    fun start(containerId: String, gpu: Boolean = true): Start {
        val now = refresh()
        if (now.any { it.containerId == containerId && it.state != VmState.STOPPED }) return Start.ALREADY_RUNNING
        // Any stopped slot will do, the lowest first; but one whose process
        // has loaded the other renderer would keep drawing with that.
        val free = connections.filter { it.service != null && now[it.index].state == VmState.STOPPED }
        if (free.isEmpty()) {
            return if (now.count { it.state != VmState.STOPPED } >= VmSlots.COUNT) Start.NO_SLOT else Start.FAILED
        }
        val slot = free.firstOrNull { call(it.index, true) { s -> s.rendererFits(containerId, gpu) } } ?: free.first()
        return if (call(slot.index, false) { it.start(containerId, gpu) }) Start.STARTED else Start.FAILED
    }

    /** [slot]'s process id and memory in KB, or null if it does not answer. */
    fun processOf(slot: Int): Pair<Int, Long>? = call(slot, null) { it.pid() to it.memoryKb() }

    fun stop(containerId: String) = call(slotOf(containerId), Unit) { it.stop() }

    /** The slot each phone's surface was last attached in, to detach it there after the phone stopped. */
    private val attachedIn = HashMap<String, Int>()

    /** A token for [detachSurface], or 0 (display-input.md section 9.3). */
    fun attachSurface(containerId: String, surface: Surface, width: Int, height: Int, rotation: Int): Int {
        val slot = slotOf(containerId) ?: return 0
        synchronized(attachedIn) { attachedIn[containerId] = slot }
        return call(slot, 0) { it.attachSurface(surface, width, height, rotation) }
    }

    fun detachSurface(containerId: String, token: Int) {
        val slot = slotOf(containerId) ?: synchronized(attachedIn) { attachedIn[containerId] }
        call(slot, Unit) { it.detachSurface(token) }
    }

    fun offerClipboard(containerId: String, text: String) = call(slotOf(containerId), Unit) { it.offerClipboard(text) }

    /** Jobs (cards K4, K5), in slot 0: false if one is running or the request is unusable. */
    fun importRom(pkg: ParcelFileDescriptor, size: Long, allowUnsigned: Boolean): Boolean =
        call(0, false) { it.importRom(pkg, size, allowUnsigned) }

    fun downloadRom(url: String, allowUnsigned: Boolean): Boolean = call(0, false) { it.downloadRom(url, allowUnsigned) }

    fun createContainer(romId: String, name: String, screen: Library.Screen = Library.Screen.DEFAULT): Boolean =
        call(0, false) { it.createContainer(romId, name, screen.width, screen.height, screen.dpi) }

    fun deleteContainer(id: String): Boolean = call(0, false) { it.deleteContainer(id) }

    fun deleteRom(id: String): Boolean = call(0, false) { it.deleteRom(id) }
}
