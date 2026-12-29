package org.nestbox.app

import android.content.Context
import android.os.Build
import android.system.ErrnoException
import android.system.Os
import android.system.OsConstants
import android.util.Log
import android.view.Choreographer
import android.view.Display
import java.io.File
import java.io.FileDescriptor
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlin.math.roundToLong

/**
 * Tells the guest when the phone's display shows a new picture, in the
 * container's `/dev/nbvsync` (display-input.md section 8.1): the guest's
 * SurfaceFlinger then ticks with the phone, not beside it. ROMs that do not
 * know the file ignore it. Main thread only, while the guest is shown.
 */
class HostVsync(private val file: File, private val display: Display) : Choreographer.FrameCallback {
    private val clock = Clock()
    private var sequence = 0
    private var running = false
    private var failed = false

    fun start() {
        running = true
        Choreographer.getInstance().postFrameCallback(this)
    }

    fun stop() {
        running = false
        Choreographer.getInstance().removeFrameCallback(this)
    }

    override fun doFrame(frameTimeNanos: Long) {
        if (!running) return
        Choreographer.getInstance().postFrameCallbackDelayed(this, INTERVAL_MS)
        val period = clock.frame(frameTimeNanos, display.refreshRate) ?: return
        val ticks = guestPeriod(period) ?: return
        write(frameTimeNanos, ticks)
    }

    /** The guest reads the file at any time: an odd number says it is being written. */
    private fun write(time: Long, period: Long) {
        var fd: FileDescriptor? = null
        try {
            fd = Os.open(file.path, OsConstants.O_RDWR or OsConstants.O_CREAT or OsConstants.O_NOFOLLOW, 0b110_100_100)
            sequence += 2
            Os.pwrite(fd, record(sequence - 1, time, period), 0)
            Os.pwrite(fd, record(sequence, time, period), 0)
        } catch (e: ErrnoException) {
            if (!failed) Log.w(Vm.TAG, "cannot write the display's timing", e)
            failed = true
        } finally {
            if (fd != null) {
                try {
                    Os.close(fd)
                } catch (_: ErrnoException) {
                }
            }
        }
    }

    /** The display's real period, from frame times about [INTERVAL_MS] apart. */
    class Clock {
        private var last = 0L
        private var rate = 0f

        /** The period in ns, or null for the first frame after a start, a pause or a change of the rate. */
        fun frame(time: Long, refreshRate: Float): Long? {
            val before = last
            val same = refreshRate == rate
            last = time
            rate = refreshRate
            if (before == 0L || !same || refreshRate < 1f) return null
            val nominal = 1e9 / refreshRate
            val passed = time - before
            if (passed <= 0 || passed > LONGEST_NS) return null
            val frames = (passed / nominal).roundToInt()
            if (frames < 1) return null
            val period = passed.toDouble() / frames
            return if (abs(period / nominal - 1) <= 0.03) period.roundToLong() else null
        }
    }

    companion object {
        private const val INTERVAL_MS = 500L
        private const val LONGEST_NS = 1_500_000_000L
        private const val MAGIC = 0x5356424e // "NBVS"
        private const val GUEST_NS = 1e9 / 60

        fun of(context: Context, id: String): HostVsync? {
            val display = if (Build.VERSION.SDK_INT >= 30) context.display else null
            @Suppress("DEPRECATION")
            val d = display ?: context.getSystemService(android.view.WindowManager::class.java)?.defaultDisplay ?: return null
            return HostVsync(File(Vm.containerDir(context, id), "root/dev/nbvsync"), d)
        }

        /**
         * The guest's screen has 60 Hz. The whole number of the phone's
         * periods that is one of the guest's (one at 60 Hz, two at 120), or
         * null where none fits (90, 144 Hz): the guest then keeps its own time.
         */
        fun guestPeriod(period: Long): Long? {
            if (period <= 0) return null
            val n = (GUEST_NS / period).roundToInt()
            if (n < 1) return null
            return (period * n).takeIf { abs(it / GUEST_NS - 1) <= 0.05 }
        }

        fun record(sequence: Int, time: Long, period: Long): ByteBuffer =
            ByteBuffer.allocateDirect(24).order(ByteOrder.LITTLE_ENDIAN)
                .putInt(MAGIC).putInt(sequence).putLong(time).putLong(period).apply { flip() }
    }
}
