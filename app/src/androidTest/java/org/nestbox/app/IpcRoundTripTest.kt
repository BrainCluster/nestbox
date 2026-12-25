package org.nestbox.app

import android.content.Intent
import android.graphics.SurfaceTexture
import android.os.ParcelFileDescriptor
import android.os.Process
import android.view.Surface
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.rule.ServiceTestRule
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.nestbox.app.ipc.IVmCallback
import org.nestbox.app.ipc.IVmService
import org.nestbox.app.ipc.JobStatus
import org.nestbox.app.ipc.VmStatus
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/** Card K1: every IVmService call and the callback, across processes. */
@RunWith(AndroidJUnit4::class)
class IpcRoundTripTest {
    @get:Rule
    val rule = ServiceTestRule()

    private fun bind(): IVmService {
        val ctx = InstrumentationRegistry.getInstrumentation().targetContext
        return IVmService.Stub.asInterface(rule.bindService(Intent(ctx, FakeVmService::class.java)))
    }

    private val updates = LinkedBlockingQueue<VmStatus>()
    private val callback = object : IVmCallback.Stub() {
        override fun onStatus(status: VmStatus) {
            updates.put(status)
        }

        override fun onJob(job: JobStatus) {
            jobs.put(job)
        }
    }
    private val jobs = LinkedBlockingQueue<JobStatus>()

    private fun next(): VmStatus = updates.poll(5, TimeUnit.SECONDS) ?: throw AssertionError("no callback")

    @Test
    fun roundTrip() {
        val s = bind()
        assertEquals(IVmService.API_VERSION, s.apiVersion())
        assertEquals(VmState.STOPPED, s.status().state)
        // The service is not in this process.
        assertNotEquals(Process.myPid(), s.status().width)

        s.addCallback(callback)
        assertEquals(VmState.STOPPED, next().state) // the current status at once

        assertFalse(s.start("missing", true))
        assertTrue(s.rendererFits("main", true))
        assertTrue(s.start("main", true))
        val starting = next()
        assertEquals(VmState.STARTING, starting.state)
        assertEquals("main", starting.containerId)
        assertTrue(starting.gpu)
        assertFalse(s.start("other", false)) // one at a time

        val tex = SurfaceTexture(false)
        val surface = Surface(tex)
        try {
            assertTrue(s.attachSurface(surface, 640, 480, 0) != 0)
            assertEquals("surface 640x480 valid=true", next().error)
        } finally {
            surface.release()
            tex.release()
        }
        s.detachSurface(1)
        assertEquals("detached", next().error)

        s.offerClipboard("héllo ✓")
        assertEquals("clip:héllo ✓", next().error)

        s.stop()
        assertEquals(VmState.STOPPING, next().state)
        assertEquals(VmState.STOPPED, next().state)

        // A descriptor crosses too: the fake reads it to the end (card K5's
        // import hands over the picked file this way).
        assertEquals(VmJobs.IDLE, jobs.poll(5, TimeUnit.SECONDS)!!.state) // the job at addCallback
        val (r, w) = ParcelFileDescriptor.createPipe()
        Thread {
            ParcelFileDescriptor.AutoCloseOutputStream(w).use { it.write(ByteArray(100_000) { 7 }) }
        }.start()
        assertTrue(s.importRom(r, 100_000, false))
        r.close()
        val j = jobs.poll(5, TimeUnit.SECONDS)!!
        assertEquals(VmJobs.NEEDS_CONFIRMATION, j.state)
        assertEquals(100_000L, j.done)

        s.removeCallback(callback)
        s.offerClipboard("after")
        assertEquals(null, updates.poll(500, TimeUnit.MILLISECONDS))
    }
}
