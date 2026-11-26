package org.nestbox.app

import android.app.Activity
import android.content.ClipboardManager
import android.content.pm.ApplicationInfo
import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Paint
import android.graphics.RectF
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.util.Log
import android.view.Choreographer
import android.view.Gravity
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.WindowManager
import android.widget.Button
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.Toast
import java.io.IOException

/**
 * Shows the guest's screen and sends it touch and key input.
 *
 * The surface view always has the guest's aspect ratio, so a position on
 * it maps straight to a guest pixel. What fills it depends on how the
 * guest renders (docs/specs/display-input.md):
 *
 * - with the GPU: the renderer ([Renderer]) presents the guest's frames on
 *   the view's Surface itself;
 * - in software: the guest's framebuffer is shared memory, and a frame
 *   callback copies its front screen into a bitmap whenever the guest has
 *   flipped ([SoftwarePresenter]).
 */
class DisplayActivity : Activity(), SurfaceHolder.Callback {
    private lateinit var surface: SurfaceView
    private var link: GuestLink? = null
    private val encoder = InputEncoder()
    private var presenter: SoftwarePresenter? = null
    private var gpuAttached = false
    /** Guest keys that are down. */
    private val held = HashSet<Int>()
    private val clipChanged = ClipboardManager.OnPrimaryClipChangedListener {
        if (hasWindowFocus()) ClipSync.offerPhoneClip(this)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)

        surface = SurfaceView(this)
        surface.holder.addCallback(this)
        surface.setOnTouchListener { _, e -> onGuestTouch(e); true }

        // The view is sized to the largest rectangle with the guest's
        // aspect ratio that fits, and centred.
        val frame = FrameLayout(this)
        frame.addView(surface, FrameLayout.LayoutParams(0, 0, Gravity.CENTER))
        frame.addOnLayoutChangeListener { _, l, t, r, b, _, _, _, _ ->
            val (w, h) = Pair(r - l, b - t)
            if (w <= 0 || h <= 0) return@addOnLayoutChangeListener
            val scale = minOf(w.toFloat() / Vm.WIDTH, h.toFloat() / Vm.HEIGHT)
            val lp = surface.layoutParams
            val (sw, sh) = Pair((Vm.WIDTH * scale).toInt(), (Vm.HEIGHT * scale).toInt())
            if (lp.width != sw || lp.height != sh) {
                lp.width = sw
                lp.height = sh
                surface.post { surface.layoutParams = lp }
            }
        }

        val bar = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER
            setBackgroundColor(Color.BLACK)
        }
        for ((label, code) in listOf(
            "◀" to InputEncoder.KEY_BACK,
            "●" to InputEncoder.KEY_HOME,
            "■" to InputEncoder.KEY_APP_SWITCH,
        )) {
            val b = Button(this).apply {
                text = label
                contentDescription = when (code) {
                    InputEncoder.KEY_BACK -> "Guest back"
                    InputEncoder.KEY_HOME -> "Guest home"
                    else -> "Guest recent apps"
                }
                setTextColor(Color.WHITE)
                setBackgroundColor(Color.TRANSPARENT)
                setOnTouchListener { v, e ->
                    when (e.actionMasked) {
                        MotionEvent.ACTION_DOWN -> link?.send(encoder.key(code, true))
                        MotionEvent.ACTION_UP -> {
                            link?.send(encoder.key(code, false))
                            v.performClick()
                        }
                        MotionEvent.ACTION_CANCEL -> link?.send(encoder.key(code, false))
                    }
                    true
                }
            }
            bar.addView(b, LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f))
        }

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(Color.BLACK)
            fitsSystemWindows = true
        }
        root.addView(frame, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, 0, 1f))
        root.addView(bar, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))
        setContentView(root)
    }

    override fun onStart() {
        super.onStart()
        try {
            link = GuestLink.connect(Vm.hostSocket(this))
        } catch (e: IOException) {
            Log.w(Vm.TAG, "no guest to show", e)
            Toast.makeText(this, "The guest is not running", Toast.LENGTH_SHORT).show()
            finish()
            return
        }
        present()
    }

    override fun onStop() {
        unpresent()
        // Lift every finger and key so the guest is not left with a stuck
        // touch or Shift.
        link?.send(encoder.touch(emptyList()))
        for (code in held) link?.send(encoder.key(code, false))
        held.clear()
        link?.close()
        link = null
        super.onStop()
    }

    override fun surfaceCreated(holder: SurfaceHolder) {}

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        unpresent()
        present()
    }

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        unpresent()
    }

    /** Starts showing guest frames if there is a guest and a surface. */
    private fun present() {
        val l = link ?: return
        val holder = surface.holder
        val frame = holder.surfaceFrame
        if (!holder.surface.isValid || frame.width() <= 0 || frame.height() <= 0) return
        if (Vm.usesGpu(this)) {
            if (!gpuAttached) {
                gpuAttached = Renderer.setSurface(holder.surface, frame.width(), frame.height(), l.width, l.height)
                if (!gpuAttached) Log.e(Vm.TAG, "the renderer did not take the display surface")
            }
        } else if (presenter == null) {
            val debuggable = applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0
            presenter = SoftwarePresenter(l, holder, debuggable).also { it.start() }
        }
    }

    private fun unpresent() {
        presenter?.stop()
        presenter = null
        if (gpuAttached) {
            Renderer.setSurface(null, 0, 0, 0, 0)
            gpuAttached = false
        }
    }

    private fun onGuestTouch(e: MotionEvent) {
        val l = link ?: return
        val (vw, vh) = Pair(surface.width, surface.height)
        if (vw <= 0 || vh <= 0) return
        val lifted = when (e.actionMasked) {
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> -2 // everything
            MotionEvent.ACTION_POINTER_UP -> e.actionIndex
            else -> -1
        }
        val pointers = ArrayList<InputEncoder.Pointer>(e.pointerCount)
        if (lifted != -2) {
            for (i in 0 until e.pointerCount) {
                if (i == lifted) continue
                val x = (e.getX(i) * l.width / vw).toInt().coerceIn(0, l.width - 1)
                val y = (e.getY(i) * l.height / vh).toInt().coerceIn(0, l.height - 1)
                pointers.add(InputEncoder.Pointer(e.getPointerId(i), x, y))
            }
        }
        l.send(encoder.touch(pointers))
    }

    /**
     * Keys go to the guest's keyboard (card X3): the phone's Back and
     * volume keys, and every key of a keyboard attached to the phone or
     * injected with `input`. The guest repeats held keys itself, so the
     * phone's repeats are dropped. Characters without a key of their own
     * (`@` from a virtual keyboard, text from `ACTION_MULTIPLE`) are
     * typed as US-keyboard keys; what cannot be typed that way has to be
     * pasted.
     */
    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        val l = link ?: return super.dispatchKeyEvent(event)
        if (event.action == KeyEvent.ACTION_MULTIPLE && event.keyCode == KeyEvent.KEYCODE_UNKNOWN) {
            type(l, event.characters ?: return true)
            return true
        }
        val code = KeyMap.forKeyCode(event.keyCode)
        if (code == null) {
            val ch = event.unicodeChar
            if (ch == 0) return super.dispatchKeyEvent(event)
            if (event.action == KeyEvent.ACTION_DOWN) type(l, String(Character.toChars(ch)))
            return true
        }
        when (event.action) {
            KeyEvent.ACTION_DOWN -> if (event.repeatCount == 0) {
                held.add(code)
                l.send(encoder.key(code, true))
            }
            KeyEvent.ACTION_UP -> {
                held.remove(code)
                l.send(encoder.key(code, false))
            }
        }
        return true
    }

    /** Presses the keys that type [text]; characters with no key are skipped. */
    private fun type(l: GuestLink, text: String) {
        for (c in text) {
            val (code, shift) = KeyMap.forChar(c) ?: continue
            if (shift) l.send(encoder.key(KeyMap.KEY_LEFTSHIFT, true))
            l.send(encoder.key(code, true))
            l.send(encoder.key(code, false))
            if (shift) l.send(encoder.key(KeyMap.KEY_LEFTSHIFT, false))
        }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) ClipSync.offerPhoneClip(this)
    }

    override fun onResume() {
        super.onResume()
        getSystemService(ClipboardManager::class.java)?.addPrimaryClipChangedListener(clipChanged)
        // The clip may have changed while the display was paused without
        // losing the window focus (an activity that finished before its
        // window showed), so there is no focus change to catch it.
        window.decorView.post { if (hasWindowFocus()) ClipSync.offerPhoneClip(this) }
    }

    override fun onPause() {
        getSystemService(ClipboardManager::class.java)?.removePrimaryClipChangedListener(clipChanged)
        super.onPause()
    }

    /**
     * Software path: draws the guest's framebuffer on its own thread, paced
     * by the host's vsync, filling the whole surface.
     */
    private class SoftwarePresenter(
        private val link: GuestLink,
        private val holder: SurfaceHolder,
        private val showStats: Boolean,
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
            if (!first && frames == lastFrames) return
            if (first) {
                windowStart = frameTimeNanos
                guestAtWindowStart = frames
            }
            first = false
            lastFrames = frames

            val t0 = System.nanoTime()
            bitmap.copyPixelsFromBuffer(link.front())
            val canvas = try {
                holder.lockHardwareCanvas()
            } catch (_: IllegalStateException) {
                null
            } ?: return
            try {
                dest.set(0f, 0f, canvas.width.toFloat(), canvas.height.toFloat())
                canvas.drawBitmap(bitmap, null, dest, paint)
                if (showStats && stats.isNotEmpty()) canvas.drawText(stats, 12f, 36f, text)
            } finally {
                holder.unlockCanvasAndPost(canvas)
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
}
