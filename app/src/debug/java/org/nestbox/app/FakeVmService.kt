package org.nestbox.app

import android.app.Service
import android.content.Intent
import android.os.IBinder
import android.os.ParcelFileDescriptor
import android.os.Process
import android.os.RemoteCallbackList
import android.view.Surface
import org.nestbox.app.ipc.IVmCallback
import org.nestbox.app.ipc.IVmService
import org.nestbox.app.ipc.JobStatus
import org.nestbox.app.ipc.VmStatus

/**
 * [IVmService] with no guest behind it, for IpcRoundTripTest (androidTest);
 * debug builds only, in its own process (`:fake`). It runs the
 * real state machine and reports what it was given through the status:
 * `error` carries the last clipboard text or surface size, and `width`
 * its own process id, so the test can tell the call crossed processes.
 */
class FakeVmService : Service() {
    private val machine = VmStateMachine()
    private val callbacks = RemoteCallbackList<IVmCallback>()
    private var note: String? = null
    private var job = JobStatus()

    private fun parcel(): VmStatus = VmService.toParcel(machine.status).apply {
        error = note
        width = Process.myPid()
    }

    private fun publish() {
        val p = parcel()
        val n = callbacks.beginBroadcast()
        for (i in 0 until n) callbacks.getBroadcastItem(i).onStatus(p)
        callbacks.finishBroadcast()
    }

    private val binder = object : IVmService.Stub() {
        override fun apiVersion() = IVmService.API_VERSION

        override fun status() = synchronized(machine) { parcel() }

        override fun rendererFits(containerId: String, gpu: Boolean) = true

        override fun start(containerId: String, gpu: Boolean): Boolean = synchronized(machine) {
            if (containerId == "missing") return false
            machine.start(containerId, gpu, 720, 1280).also { if (it) publish() }
        }

        override fun stop() = synchronized(machine) {
            if (machine.stop()) {
                publish()
                machine.exited(0, getString(R.string.vm_stopped_by_itself, 0))
                publish()
            }
        }

        override fun addCallback(callback: IVmCallback) {
            callbacks.register(callback)
            callback.onStatus(status())
            callback.onJob(job)
        }

        override fun removeCallback(callback: IVmCallback) {
            callbacks.unregister(callback)
        }

        override fun attachSurface(surface: Surface, width: Int, height: Int, rotation: Int): Int = synchronized(machine) {
            note = "surface ${width}x$height valid=${surface.isValid}"
            publish()
            if (surface.isValid) 1 else 0
        }

        override fun detachSurface(token: Int) = synchronized(machine) {
            note = "detached"
            publish()
        }

        override fun offerClipboard(text: String) = synchronized(machine) {
            note = "clip:$text"
            publish()
        }

        /** Reads the whole descriptor and reports how many bytes came. */
        override fun importRom(pkg: ParcelFileDescriptor, size: Long, allowUnsigned: Boolean): Boolean {
            val n = ParcelFileDescriptor.AutoCloseInputStream(pkg).use { it.readBytes().size.toLong() }
            job = JobStatus().apply {
                kind = VmJobs.IMPORT_ROM
                state = if (allowUnsigned) VmJobs.DONE else VmJobs.NEEDS_CONFIRMATION
                done = n
                total = size
            }
            val j = job
            val c = callbacks.beginBroadcast()
            for (i in 0 until c) callbacks.getBroadcastItem(i).onJob(j)
            callbacks.finishBroadcast()
            return true
        }

        override fun downloadRom(url: String, allowUnsigned: Boolean) = false

        override fun createContainer(romId: String, name: String, width: Int, height: Int, dpi: Int) = false

        override fun deleteContainer(containerId: String) = false

        override fun deleteRom(romId: String) = false

        override fun job(): JobStatus = job

        override fun pid() = Process.myPid()

        override fun memoryKb() = 1234L
    }

    override fun onBind(intent: Intent?): IBinder = binder
}
