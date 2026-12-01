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
 * The UI process's handle on the `:vm` process (docs/specs/host-ipc.md
 * section 6). Binds [VmService] once, for as long as the UI process lives,
 * and mirrors its status in [status]. Calls are synchronous binder calls,
 * all short; none of them waits for the guest.
 */
object VmClient {
    private val _status = MutableStateFlow(VmStateMachine.Status())

    /** The guest's status as the `:vm` process last reported it. */
    val status: StateFlow<VmStateMachine.Status> = _status

    /** A job of the `:vm` process ([VmJobs]), as last reported. */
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

    @Volatile
    private var service: IVmService? = null
    private var bound = false
    private val main = Handler(Looper.getMainLooper())
    private val waiting = ArrayList<(IVmService?) -> Unit>()

    fun fromParcel(s: VmStatus) = VmStateMachine.Status(s.state, s.containerId, s.gpu, s.error, s.width, s.height)

    private val callback = object : IVmCallback.Stub() {
        override fun onStatus(status: VmStatus) {
            _status.value = fromParcel(status)
        }

        override fun onJob(job: JobStatus) {
            _job.value = fromParcel(job)
        }
    }

    private val connection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName?, binder: IBinder) {
            val s = IVmService.Stub.asInterface(binder)
            service = s
            try {
                s.addCallback(callback)
            } catch (e: RemoteException) {
                Log.w(Vm.TAG, "vm service: $e")
            }
            val ready = synchronized(waiting) { ArrayList(waiting).also { waiting.clear() } }
            for (r in ready) r(s)
        }

        override fun onServiceDisconnected(name: ComponentName?) {
            // The :vm process died; the binding brings it back.
            service = null
            val last = _status.value
            if (last.state != VmState.STOPPED) {
                _status.value = VmStateMachine.Status(
                    VmState.STOPPED, last.containerId, error = "The guest's process ended unexpectedly.",
                )
            }
        }
    }

    /** Binds the service if not yet bound. Main thread. */
    fun bind(context: Context) {
        if (bound) return
        bound = true
        val app = context.applicationContext
        app.bindService(Intent(app, VmService::class.java), connection, Context.BIND_AUTO_CREATE)
    }

    /**
     * Runs [block] on the main thread with the service once it is
     * connected, or with null after [timeoutMs].
     */
    fun withService(context: Context, timeoutMs: Long = 3000, block: (IVmService?) -> Unit) {
        bind(context)
        service?.let { s -> main.post { block(s) }; return }
        var done = false
        val once: (IVmService?) -> Unit = { s ->
            main.post {
                if (!done) {
                    done = true
                    block(s)
                }
            }
        }
        synchronized(waiting) { waiting.add(once) }
        main.postDelayed({
            synchronized(waiting) { waiting.remove(once) }
            once(service)
        }, timeoutMs)
    }

    private inline fun <T> call(default: T, f: (IVmService) -> T): T {
        val s = service ?: return default
        return try {
            f(s)
        } catch (e: RemoteException) {
            Log.w(Vm.TAG, "vm service call failed: $e")
            default
        }
    }

    /**
     * Asks the service for its status now, rather than waiting for the
     * callback (which is one-way and may still be on its way).
     */
    fun refresh(): VmStateMachine.Status {
        val s = call(null) { it.status() } ?: return _status.value
        return fromParcel(s).also { _status.value = it }
    }

    /** False if a container is running or [containerId] has no guest system. */
    fun start(containerId: String, gpu: Boolean = true): Boolean = call(false) { it.start(containerId, gpu) }

    fun stop() = call(Unit) { it.stop() }

    /** A token for [detachSurface], or 0 (display-input.md section 9.3). */
    fun attachSurface(surface: Surface, width: Int, height: Int, rotation: Int): Int =
        call(0) { it.attachSurface(surface, width, height, rotation) }

    fun detachSurface(token: Int) = call(Unit) { it.detachSurface(token) }

    fun offerClipboard(text: String) = call(Unit) { it.offerClipboard(text) }

    /** Jobs (cards K4, K5): false if one is running or the request is unusable. */
    fun importRom(pkg: ParcelFileDescriptor, size: Long, allowUnsigned: Boolean): Boolean =
        call(false) { it.importRom(pkg, size, allowUnsigned) }

    fun downloadRom(url: String, allowUnsigned: Boolean): Boolean = call(false) { it.downloadRom(url, allowUnsigned) }

    fun createContainer(romId: String, name: String, screen: Library.Screen = Library.Screen.DEFAULT): Boolean =
        call(false) { it.createContainer(romId, name, screen.width, screen.height, screen.dpi) }

    fun deleteContainer(id: String): Boolean = call(false) { it.deleteContainer(id) }

    fun deleteRom(id: String): Boolean = call(false) { it.deleteRom(id) }
}
