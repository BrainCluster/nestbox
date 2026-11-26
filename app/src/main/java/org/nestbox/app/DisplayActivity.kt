package org.nestbox.app

import android.app.Activity
import android.content.ClipboardManager
import android.content.pm.ApplicationInfo
import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Paint
import android.graphics.PorterDuff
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
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.WindowManager
import android.widget.Button
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.Toast
import java.io.IOException

/**
 * Shows the guest's screen and sends it touch and key input (cards M4, K3).
 *
 * The surface view always has the guest's aspect ratio, so a position on
 * it maps straight to a guest pixel. What fills it depends on how the
 * guest renders (docs/specs/display-input.md):
 *
 * - with the GPU: the renderer in the `:vm` process presents the guest's
 *   frames on the view's Surface, which goes there through
 *   `IVmService.attachSurface` (docs/specs/host-ipc.md);
 * - in software: the guest's framebuffer is shared memory, and a frame
 *   callback copies its front screen into a bitmap whenever the guest has
 *   flipped ([SoftwarePresenter]).
 *
 * The activity runs full screen (the phone's bars come back with a swipe).
 * The guest's Back, Home and Recents buttons sit in the strip beside the
 * guest's screen: below it when the phone is upright, to its right when
 * it lies sideways. Rotating the phone only lays the views out again.
 */
class DisplayActivity : Activity(), SurfaceHolder.Callback {
    private lateinit var surface: SurfaceView
    private lateinit var bar: LinearLayout
    private var link: GuestLink? = null
    private val encoder = InputEncoder()
    private var presenter: SoftwarePresenter? = null
    private var gpuAttached = false
    /** The guest being shown. */
    private var shown: VmStateMachine.Status? = null
    /** Guest keys that are down. */
    private val held = HashSet<Int>()
    private val clipChanged = ClipboardManager.OnPrimaryClipChangedListener {
        if (hasWindowFocus()) offerClip()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        VmClient.bind(this)

        surface = SurfaceView(this)
        surface.holder.addCallback(this)
        surface.setOnTouchListener { _, e -> onGuestTouch(e); true }

        bar = LinearLayout(this).apply { gravity = Gravity.CENTER }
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
                setTextColor(Color.LTGRAY)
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
            bar.addView(b)
        }

        val root = FrameLayout(this).apply { setBackgroundColor(Color.BLACK) }
        root.addView(surface, FrameLayout.LayoutParams(0, 0))
        root.addView(bar, FrameLayout.LayoutParams(0, 0))
        root.addOnLayoutChangeListener { v, l, t, r, b, _, _, _, _ ->
            layoutGuest(r - l - v.paddingLeft - v.paddingRight, b - t - v.paddingTop - v.paddingBottom)
        }
        // Keep clear of a camera cutout; the bars themselves are hidden.
        root.setOnApplyWindowInsetsListener { v, insets ->
            val c = insets.getInsets(WindowInsets.Type.displayCutout() or WindowInsets.Type.systemBars())
            v.setPadding(c.left, c.top, c.right, c.bottom)
            insets
        }
        setContentView(root)
        window.insetsController?.let {
            it.hide(WindowInsets.Type.systemBars())
            it.systemBarsBehavior = WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        }
    }

    /**
     * Places the guest's screen and the button strip in a [w] x [h] area:
     * the strip takes one edge (the bottom if the area is upright, the right
     * if it lies sideways), and the guest gets the largest rectangle of its
     * aspect ratio in the rest, centred.
     */
    private fun layoutGuest(w: Int, h: Int) {
        if (w <= 0 || h <= 0) return
        val strip = (48 * resources.displayMetrics.density).toInt()
        val upright = h >= w
        val (aw, ah) = if (upright) Pair(w, h - strip) else Pair(w - strip, h)
        val gw0 = shown?.width?.takeIf { it > 0 } ?: Vm.WIDTH
        val gh0 = shown?.height?.takeIf { it > 0 } ?: Vm.HEIGHT
        val scale = minOf(aw.toFloat() / gw0, ah.toFloat() / gh0)
        val (gw, gh) = Pair((gw0 * scale).toInt(), (gh0 * scale).toInt())
        val sl = surface.layoutParams as FrameLayout.LayoutParams
        val bl = bar.layoutParams as FrameLayout.LayoutParams
        val newSurface = FrameLayout.LayoutParams(gw, gh).apply {
            leftMargin = (aw - gw) / 2
            topMargin = (ah - gh) / 2
        }
        val newBar = if (upright) {
            FrameLayout.LayoutParams(gw, strip).apply {
                leftMargin = (aw - gw) / 2
                topMargin = ah
            }
        } else {
            FrameLayout.LayoutParams(strip, gh).apply {
                leftMargin = aw
                topMargin = (ah - gh) / 2
            }
        }
        val o = if (upright) LinearLayout.HORIZONTAL else LinearLayout.VERTICAL
        if (same(sl, newSurface) && same(bl, newBar) && bar.orientation == o) return
        surface.post {
            surface.layoutParams = newSurface
            bar.orientation = o
            for (i in 0 until bar.childCount) {
                bar.getChildAt(i).layoutParams = if (upright) {
                    LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.MATCH_PARENT, 1f)
                } else {
                    LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, 0, 1f)
                }
            }
            bar.layoutParams = newBar
        }
    }

    private fun same(a: FrameLayout.LayoutParams, b: FrameLayout.LayoutParams) =
        a.width == b.width && a.height == b.height && a.leftMargin == b.leftMargin && a.topMargin == b.topMargin

    override fun onStart() {
        super.onStart()
        VmClient.withService(this) { _ ->
            if (isFinishing || isDestroyed) return@withService
            val s = VmClient.refresh()
            val id = s.containerId
            if (id == null || (s.state != VmState.STARTING && s.state != VmState.RUNNING)) {
                Toast.makeText(this, "The guest is not running", Toast.LENGTH_SHORT).show()
                finish()
                return@withService
            }
            try {
                link = GuestLink.connect(Vm.hostSocket(this, id))
            } catch (e: IOException) {
                Log.w(Vm.TAG, "no guest to show", e)
                Toast.makeText(this, "The guest is not running", Toast.LENGTH_SHORT).show()
                finish()
                return@withService
            }
            shown = s
            window.decorView.requestLayout()
            present()
        }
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
        shown = null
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
        val s = shown ?: return
        val holder = surface.holder
        val frame = holder.surfaceFrame
        if (!holder.surface.isValid || frame.width() <= 0 || frame.height() <= 0) return
        if (s.gpu) {
            if (!gpuAttached) {
                gpuAttached = VmClient.attachSurface(holder.surface, frame.width(), frame.height())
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
            VmClient.detachSurface()
            gpuAttached = false
        }
    }

    /** The phone's clipboard to the guest, if it changed (card X3). */
    private fun offerClip() {
        ClipSync.newPhoneClip(this)?.let { VmClient.offerClipboard(it) }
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
        if (hasFocus) offerClip()
    }

    override fun onResume() {
        super.onResume()
        getSystemService(ClipboardManager::class.java)?.addPrimaryClipChangedListener(clipChanged)
        // The clip may have changed while the display was paused without
        // losing the window focus (an activity that finished before its
        // window showed), so there is no focus change to catch it.
        window.decorView.post { if (hasWindowFocus()) offerClip() }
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
                // The guest leaves the fourth byte at 0, and the hardware
                // canvas blends the bitmap as if that were its alpha despite
                // setHasAlpha(false): each frame was added onto the buffer's
                // old content, and a few frames of an animation (the app
                // drawer opening) turned the screen white. Over black, the
                // blend gives exactly the guest's pixel.
                canvas.drawColor(Color.BLACK, PorterDuff.Mode.SRC)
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
