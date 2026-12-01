package org.nestbox.app

import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Paint
import android.graphics.PorterDuff
import android.graphics.RectF
import android.os.Handler
import android.os.HandlerThread
import android.util.Log
import android.view.Choreographer
import android.view.Surface

/**
 * Software path: draws the guest's framebuffer on its own thread, paced
 * by the host's vsync, filling the whole surface.
 */
class SoftwarePresenter(
    private val link: GuestLink,
    private val surface: Surface,
    private val showStats: Boolean,
    /** At most one drawn frame per this many ms (the home screen's preview). */
    private val minIntervalMs: Long = 0,
) : Choreographer.FrameCallback {
    private val thread = HandlerThread("nb-display")
    private lateinit var handler: Handler
    private val bitmap = Bitmap.createBitmap(link.width, link.height, Bitmap.Config.ARGB_8888).apply {
        // The fourth byte of a guest pixel is padding, not alpha.
        setHasAlpha(false)
    }
    private val dest = RectF()
    private val paint = Paint(Paint.FILTER_BITMAP_FLAG)
    private val text = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.YELLOW
        textSize = 28f
        setShadowLayer(3f, 0f, 0f, Color.BLACK)
    }

    @Volatile
    private var running = false

    /** The guest screen's rotation: the frame is drawn turned by it. */
    @Volatile
    var rotation = 0
    private var drawnRotation = -1
    private var lastDrawn = 0L
    private var lastFrames = 0
    private var first = true

    // Statistics over the last second.
    private var windowStart = 0L
    private var shown = 0
    private var guestAtWindowStart = 0
    private var copyNanos = 0L
    private var stats = ""

    fun start() {
        running = true
        thread.start()
        handler = Handler(thread.looper)
        handler.post { Choreographer.getInstance().postFrameCallback(this) }
    }

    fun stop() {
        running = false
        thread.quitSafely()
        try {
            thread.join(500)
        } catch (_: InterruptedException) {
        }
    }

    override fun doFrame(frameTimeNanos: Long) {
        if (!running) return
        Choreographer.getInstance().postFrameCallback(this)
        val frames = link.frames()
        val r = rotation
        if (!first && frames == lastFrames && r == drawnRotation) return
        if (!first && minIntervalMs > 0 && frameTimeNanos - lastDrawn < minIntervalMs * 1_000_000) return
        lastDrawn = frameTimeNanos
        drawnRotation = r
        if (first) {
            windowStart = frameTimeNanos
            guestAtWindowStart = frames
        }
        first = false
        lastFrames = frames

        val t0 = System.nanoTime()
        bitmap.copyPixelsFromBuffer(link.front())
        val canvas = try {
            surface.lockHardwareCanvas()
        } catch (_: Exception) {
            null
        } ?: return
        try {
            val (cw, ch) = Pair(canvas.width.toFloat(), canvas.height.toFloat())
            // The guest's frame is in its natural position; turned the
            // way the guest's display turns it (natural x, y to the
            // rotated screen's y, w - x for a quarter turn), and
            // stretched to the surface.
            when (r) {
                1 -> {
                    canvas.translate(0f, ch)
                    canvas.rotate(-90f)
                }
                2 -> {
                    canvas.translate(cw, ch)
                    canvas.rotate(180f)
                }
                3 -> {
                    canvas.translate(cw, 0f)
                    canvas.rotate(90f)
                }
            }
            if (r % 2 == 1) dest.set(0f, 0f, ch, cw) else dest.set(0f, 0f, cw, ch)
            // The guest leaves the fourth byte at 0, and the hardware
            // canvas blends the bitmap as if that were its alpha despite
            // setHasAlpha(false): each frame was added onto the buffer's
            // old content, and a few frames of an animation (the app
            // drawer opening) turned the screen white. Over black, the
            // blend gives exactly the guest's pixel.
            canvas.drawColor(Color.BLACK, PorterDuff.Mode.SRC)
            canvas.drawBitmap(bitmap, null, dest, paint)
            if (showStats && stats.isNotEmpty()) {
                canvas.setMatrix(null)
                canvas.drawText(stats, 12f, 36f, text)
            }
        } finally {
            surface.unlockCanvasAndPost(canvas)
        }
        copyNanos += System.nanoTime() - t0
        shown++

        val elapsed = frameTimeNanos - windowStart
        if (elapsed >= 1_000_000_000L) {
            val guest = frames - guestAtWindowStart
            val perFrameMs = copyNanos / 1e6 / shown
            stats = "guest %d fps, shown %d, %.1f ms/frame".format(
                guest * 1_000_000_000L / elapsed, shown * 1_000_000_000L / elapsed, perFrameMs,
            )
            Log.d(Vm.TAG, "display: $stats")
            windowStart = frameTimeNanos
            guestAtWindowStart = frames
            shown = 0
            copyNanos = 0
        }
    }
}
