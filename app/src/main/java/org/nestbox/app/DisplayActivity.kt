package org.nestbox.app

import android.app.Activity
import android.content.ClipboardManager
import android.content.pm.ActivityInfo
import android.content.pm.ApplicationInfo
import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Paint
import android.graphics.PorterDuff
import android.graphics.RectF
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.provider.Settings
import android.util.Log
import android.view.Choreographer
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.OrientationEventListener
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.WindowManager
import android.widget.FrameLayout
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
 * The activity uses the whole screen, under the camera cutout too (the
 * phone's bars come back over it with a swipe). The guest draws its own
 * Back, Home and Recents buttons.
 *
 * Rotation (docs/specs/display-input.md section 11): the guest's
 * NestboxDisplay app writes the guest screen's rotation to a file in the
 * container; this activity turns itself to the same rotation and shows the
 * guest's frame turned so that it is upright, with touches mapped back. When
 * the phone is turned and its auto-rotate is on, the guest is asked for the
 * matching rotation; its window manager decides.
 */
class DisplayActivity : Activity(), SurfaceHolder.Callback {
    private lateinit var surface: SurfaceView
    private var link: GuestLink? = null
    private val encoder = InputEncoder()
    private var presenter: SoftwarePresenter? = null
    private var gpuAttached = false
    /** The guest being shown. */
    private var shown: VmStateMachine.Status? = null
    /** Guest keys that are down. */
    private val held = HashSet<Int>()
    /** The guest screen's rotation, 0 to 3 (Surface.ROTATION_*). */
    private var rotation = 0
    /** The rotation last asked of the guest, or -1. */
    private var requested = -1
    private val main = Handler(Looper.getMainLooper())
    private val pollRotation = object : Runnable {
        override fun run() {
            if (link?.isClosed() == true) relink()
            readGuestRotation()
            main.postDelayed(this, ROTATION_POLL_MS)
        }
    }
    private var orientationListener: OrientationEventListener? = null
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

        val root = FrameLayout(this).apply { setBackgroundColor(Color.BLACK) }
        root.addView(surface, FrameLayout.LayoutParams(0, 0))
        root.addOnLayoutChangeListener { _, l, t, r, b, _, _, _, _ -> layoutGuest(r - l, b - t) }
        setContentView(root)
        // The whole screen, under the camera cutout too: a guest with the
        // phone's own resolution (card K8) then fills it. The phone's bars
        // are hidden and come back over the guest with a swipe.
        if (Build.VERSION.SDK_INT >= 30) {
            window.setDecorFitsSystemWindows(false)
            window.attributes = window.attributes.apply {
                layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
            }
            window.insetsController?.let {
                it.hide(WindowInsets.Type.systemBars())
                it.systemBarsBehavior = WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            }
        } else {
            window.attributes = window.attributes.apply {
                layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
            }
            @Suppress("DEPRECATION")
            window.decorView.systemUiVisibility = View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY or
                View.SYSTEM_UI_FLAG_FULLSCREEN or View.SYSTEM_UI_FLAG_HIDE_NAVIGATION or
                View.SYSTEM_UI_FLAG_LAYOUT_STABLE or View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN or
                View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
        }
    }

    /**
     * Gives the guest's screen the largest rectangle of its aspect ratio in
     * the [w] x [h] window, centred. The guest draws its own Back, Home and
     * Recents buttons (`qemu.hw.mainkeys=0`, set by nb-run).
     */
    private fun layoutGuest(w: Int, h: Int) {
        if (w <= 0 || h <= 0) return
        val nw = shown?.width?.takeIf { it > 0 } ?: Vm.WIDTH
        val nh = shown?.height?.takeIf { it > 0 } ?: Vm.HEIGHT
        // Turned a quarter, the guest's screen is as wide as it was high.
        val (gw0, gh0) = if (rotation % 2 == 1) Pair(nh, nw) else Pair(nw, nh)
        val scale = minOf(w.toFloat() / gw0, h.toFloat() / gh0)
        val (gw, gh) = Pair((gw0 * scale).toInt(), (gh0 * scale).toInt())
        val sl = surface.layoutParams as FrameLayout.LayoutParams
        val newSurface = FrameLayout.LayoutParams(gw, gh).apply {
            leftMargin = (w - gw) / 2
            topMargin = (h - gh) / 2
        }
        if (same(sl, newSurface)) return
        surface.post { surface.layoutParams = newSurface }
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
            rotation = 0
            requested = -1
            // Held at the guest's orientation from the start: turning the
            // phone must not turn this activity, only ask the guest
            // (otherwise a guest that stays upright was turned with the
            // phone and shown small between black bars). Portrait until the
            // guest's rotation file says otherwise.
            if (s.width <= s.height) requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
            readGuestRotation()
            main.postDelayed(pollRotation, ROTATION_POLL_MS)
            startOrientationListener()
            window.decorView.requestLayout()
            present()
        }
    }

    override fun onStop() {
        main.removeCallbacks(pollRotation)
        orientationListener?.disable()
        orientationListener = null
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

    /**
     * The guest this activity showed has ended. Once the virtual phone runs
     * again (a restart while the display stayed open), show the new guest;
     * until then the last picture stays. Called every [ROTATION_POLL_MS].
     */
    private fun relink() {
        val s = VmClient.refresh()
        val id = s.containerId ?: return
        if (s.state != VmState.STARTING && s.state != VmState.RUNNING) return
        val l = try {
            GuestLink.connect(Vm.hostSocket(this, id))
        } catch (_: IOException) {
            return // not up yet: next time
        }
        Log.i(Vm.TAG, "display: the guest restarted; showing the new one")
        unpresent()
        link?.close()
        held.clear()
        link = l
        shown = s
        rotation = 0
        requested = -1
        if (s.width <= s.height) requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
        window.decorView.requestLayout()
        present()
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
                // The renderer turns the frame clockwise; the guest's
                // rotation turns it counterclockwise.
                val degrees = (360 - 90 * rotation) % 360
                gpuAttached = VmClient.attachSurface(holder.surface, frame.width(), frame.height(), degrees)
                if (!gpuAttached) Log.e(Vm.TAG, "the renderer did not take the display surface")
            }
        } else if (presenter == null) {
            val debuggable = applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0
            presenter = SoftwarePresenter(l, holder, debuggable).also {
                it.rotation = rotation
                it.start()
            }
        }
    }

    /**
     * Reads the guest screen's rotation and, when it changed, turns this
     * activity to match. Only for guests whose screen is upright in its
     * natural position, like the phone's (the default 720x1280); a guest
     * with a landscape screen is shown as before.
     */
    private fun readGuestRotation() {
        val s = shown ?: return
        val id = s.containerId ?: return
        if (s.width > s.height) return
        val r = try {
            GuestFiles.rotationFile(this, id).readText().trim().toInt()
        } catch (_: Exception) {
            return
        }
        if (r !in 0..3 || r == rotation) return
        Log.i(Vm.TAG, "guest rotation $r")
        rotation = r
        requestedOrientation = when (r) {
            1 -> ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE
            2 -> ActivityInfo.SCREEN_ORIENTATION_REVERSE_PORTRAIT
            3 -> ActivityInfo.SCREEN_ORIENTATION_REVERSE_LANDSCAPE
            else -> ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
        }
        presenter?.rotation = r
        // The surface is laid out again for the new shape; a GPU surface is
        // attached again with the new rotation.
        unpresent()
        window.decorView.requestLayout()
        present()
    }

    /**
     * The phone's physical orientation, asked of the guest when the phone's
     * auto-rotate is on. Upside down is left out, as on most phones.
     */
    private fun startOrientationListener() {
        orientationListener?.disable()
        orientationListener = object : OrientationEventListener(this) {
            override fun onOrientationChanged(degrees: Int) {
                if (degrees == ORIENTATION_UNKNOWN) return
                // Degrees the phone is turned clockwise; with a margin, so
                // that it does not flip between two at 45 degrees.
                val want = when (degrees) {
                    in 0..30, in 330..359 -> 0
                    in 60..120 -> 3
                    in 240..300 -> 1
                    else -> return
                }
                if (want == requested) return
                val auto = Settings.System.getInt(contentResolver, Settings.System.ACCELEROMETER_ROTATION, 0) == 1
                if (!auto) return
                askGuest(want)
            }
        }.also { if (it.canDetectOrientation()) it.enable() }
    }

    private fun askGuest(r: Int) {
        val id = shown?.containerId ?: return
        val f = GuestFiles.rotationRequestFile(this, id)
        // NestboxDisplay creates the file; written in place, it keeps the
        // guest's owner and mode.
        if (!f.isFile) return
        try {
            f.writeText("$r\n")
            requested = r
            Log.i(Vm.TAG, "asked the guest for rotation $r")
        } catch (e: IOException) {
            Log.w(Vm.TAG, "cannot ask the guest to rotate", e)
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
                // The view shows the guest turned by its rotation; the guest's
                // touch screen is in its natural position (the inverse of
                // what Android's input reader does for each rotation).
                val u = e.getX(i) / vw
                val v = e.getY(i) / vh
                val (nu, nv) = when (rotation) {
                    1 -> Pair(1 - v, u)
                    2 -> Pair(1 - u, 1 - v)
                    3 -> Pair(v, 1 - u)
                    else -> Pair(u, v)
                }
                val x = (nu * l.width).toInt().coerceIn(0, l.width - 1)
                val y = (nv * l.height).toInt().coerceIn(0, l.height - 1)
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

        /** The guest screen's rotation: the frame is drawn turned by it. */
        @Volatile
        var rotation = 0
        private var drawnRotation = -1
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
                holder.lockHardwareCanvas()
            } catch (_: IllegalStateException) {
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

    private companion object {
        const val ROTATION_POLL_MS = 250L
    }
}
