package org.nestbox.app

import android.app.ActivityManager
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.graphics.Bitmap
import android.provider.MediaStore
import android.view.PixelCopy
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.OnBackPressedCallback
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.ComposeView
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import kotlin.concurrent.thread
import android.content.ClipboardManager
import android.content.pm.ActivityInfo
import android.content.pm.ApplicationInfo
import android.graphics.Color
import android.hardware.display.DisplayManager
import android.os.Build
import android.os.Bundle
import android.os.FileObserver
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.provider.Settings
import android.util.Log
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
import java.io.File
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
 * Back, Home and Recents buttons. A handle on the left edge opens Nestbox's
 * menu over the guest ([DisplayMenu], display-input.md section 13).
 *
 * Rotation (docs/specs/display-input.md section 11): the guest's
 * NestboxDisplay app writes the guest screen's rotation to a file in the
 * container; this activity turns itself to the same rotation and shows the
 * guest's frame turned so that it is upright, with touches mapped back. When
 * the phone is turned and its auto-rotate is on, the guest is asked for the
 * matching rotation; its window manager decides.
 *
 * Each virtual phone has a display of its own, in a task of its own (card
 * P5): the phone is in the intent's data ([intent]), and Android keeps one
 * task per phone (`documentLaunchMode="intoExisting"`), listed under the
 * phone's name in the phone's recent apps.
 */
class DisplayActivity : ComponentActivity(), SurfaceHolder.Callback {
    override fun attachBaseContext(newBase: Context) {
        super.attachBaseContext(AppLanguageStore.wrap(newBase))
    }

    private lateinit var surface: SurfaceView
    private var link: GuestLink? = null
    private var sensors: SensorBridge? = null
    private var vsync: HostVsync? = null
    private val encoder = InputEncoder()
    private var presenter: SoftwarePresenter? = null
    private var gpuAttached = false
    private var gpuToken = 0

    /** The virtual phone this display is for. */
    private var containerId: String? = null

    /** The guest being shown. */
    private var shown: VmStateMachine.Status? = null

    /**
     * The guest screen's width x height, kept while the activity is stopped
     * ([shown] is null then). Without it the first layout pass on the way back
     * uses the 16:9 default and the picture is squeezed until the service
     * answers with the real size (a second or more later).
     */
    private var guestWidth = 0
    private var guestHeight = 0
    /** Guest keys that are down. */
    private val held = HashSet<Int>()
    /** The guest screen's rotation, 0 to 3 (Surface.ROTATION_*). */
    private var rotation = 0
    /**
     * The rotation the picture is drawn for. It follows [rotation] when this
     * phone's own display has turned ([drawTurned]), not before: then the
     * picture stays where it is on the glass while the phone turns, and the
     * guest's own animation is the only one seen.
     */
    private var drawn = 0
    private val drawAnyway = Runnable { drawTurned() }
    private val displayListener = object : DisplayManager.DisplayListener {
        override fun onDisplayAdded(displayId: Int) {}
        override fun onDisplayRemoved(displayId: Int) {}
        override fun onDisplayChanged(displayId: Int) {
            // Upside down, the window keeps its shape: nothing is measured.
            @Suppress("DEPRECATION")
            if ((rotation - drawn) % 2 == 0 && windowManager.defaultDisplay.rotation == rotation) drawTurned()
        }
    }
    private var rotationWatch: FileObserver? = null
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

    /** Nestbox's menu over the guest. */
    private var menuOpen by mutableStateOf(false)

    /** Opens or closes the card; FPS is sampled while it is open (or the HUD is on). */
    private fun showMenu(open: Boolean) {
        menuOpen = open
        startHudSampling()
    }
    private var menuState by mutableStateOf(DisplayMenuState())
    private var statsOpen by mutableStateOf(false)

    /** The FPS display over the guest (FpsHud): off unless turned on in the menu. */
    private var hudEnabled by mutableStateOf(false)
    private var hudFps by mutableIntStateOf(-1)
    private var hudCpu by mutableIntStateOf(-1)
    private var hudJob: Job? = null

    /** Why the last install failed, shown until dismissed. */
    private var installFailure by mutableStateOf<String?>(null)

    /** The phone app being installed into the guest from the panel's Apps tab, or null. */
    private var phoneInstalling by mutableStateOf<String?>(null)
    /** The phone apps installed into the guest from the panel's Apps tab. */
    private var phoneInstalled by mutableStateOf<Set<String>>(emptySet())

    private val pickApk = registerForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri == null) return@registerForActivityResult
        toast(getString(R.string.main_installing))
        thread(name = "nb-install") {
            val o = ApkInstaller.install(this, uri, containerId)
            runOnUiThread {
                when (o) {
                    is ApkInstaller.Outcome.Installed ->
                        Toast.makeText(this, getString(R.string.main_installed, o.label), Toast.LENGTH_LONG).show()
                    // Too long for a toast: the reason and where the app would go instead.
                    is ApkInstaller.Outcome.Failed -> installFailure = o.reason
                }
            }
        }
    }

    private val menuActions = object : DisplayMenuActions {
        override fun guestKey(code: Int) {
            val l = link ?: return
            l.send(encoder.key(code, true))
            l.send(encoder.key(code, false))
        }

        // Some file managers label APKs as plain binary data.
        override fun installApp() =
            pickApk.launch(arrayOf("application/vnd.android.package-archive", "application/octet-stream"))

        override fun installPhoneApp(packageName: String) {
            if (phoneInstalling != null) return
            phoneInstalling = packageName
            val id = shown?.containerId ?: containerId
            // Installing blocks (guest shell, pm): off the main thread. Run by the activity, not
            // the card's composition, so closing the card does not cancel it or lose its result.
            thread(name = "nb-phone-install") {
                val o = ApkInstaller.installPhoneApp(this@DisplayActivity, packageName, id)
                runOnUiThread {
                    phoneInstalling = null
                    when (o) {
                        is ApkInstaller.Outcome.Installed -> {
                            phoneInstalled = phoneInstalled + packageName
                            Toast.makeText(
                                this@DisplayActivity, getString(R.string.phone_apps_installed_toast, o.label), Toast.LENGTH_SHORT,
                            ).show()
                        }
                        is ApkInstaller.Outcome.Failed -> installFailure = o.reason
                    }
                }
            }
        }

        override fun screenshot() = this@DisplayActivity.screenshot()

        override fun stats() {
            statsOpen = true
        }

        override fun toggleFpsHud() {
            hudEnabled = !hudEnabled
            FpsHud.setEnabled(this@DisplayActivity, hudEnabled)
            menuState = menuState.copy(fpsHud = hudEnabled)
            startHudSampling()
        }

        override fun openSettings() {
            val id = shown?.containerId ?: return
            startActivity(Intent(this@DisplayActivity, SettingsActivity::class.java).putExtra(SettingsActivity.EXTRA_CONTAINER, id))
        }

        override fun backToNestbox() {
            // Into the home screen's own task. This phone's task stays in
            // the recent apps, to come back to while the phone runs.
            showHome()
        }

        override fun stop() {
            containerId?.let { VmClient.stop(it) }
            showHome()
            finishAndRemoveTask()
        }
    }

    private fun showHome() {
        startActivity(
            Intent(this, MainActivity::class.java).addFlags(
                Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP,
            ),
        )
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        // The guest animates its own turns (display-input.md section 11).
        window.attributes = window.attributes.apply {
            rotationAnimation = WindowManager.LayoutParams.ROTATION_ANIMATION_JUMPCUT
        }
        containerId = containerOf(intent)
        containerId?.let {
            val sc = Library.screen(Vm.containerDir(this, it))
            if (sc.isValid) {
                guestWidth = sc.width
                guestHeight = sc.height
            }
        }
        VmClient.bind(this)
        // A phone stopped elsewhere (the home screen, its notification)
        // takes its task out of the recent apps.
        lifecycleScope.launch {
            var seen = false
            VmClient.slots.collect { slots ->
                val id = containerId ?: return@collect
                val state = VmStateMachine.statusOf(slots, id).state
                if (state == VmState.STARTING || state == VmState.RUNNING) {
                    seen = true
                } else if (seen && state == VmState.STOPPED && !isFinishing) {
                    finishAndRemoveTask()
                }
            }
        }

        hudEnabled = FpsHud.isEnabled(this)
        surface = SurfaceView(this)
        surface.holder.addCallback(this)
        surface.setOnTouchListener { _, e -> onGuestTouch(e); true }

        // Sizes the guest's surface in the same pass as the window, so that a
        // turned window is never drawn with the old shape.
        val root = object : FrameLayout(this) {
            override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
                val w = MeasureSpec.getSize(widthMeasureSpec)
                val h = MeasureSpec.getSize(heightMeasureSpec)
                // The window has the shape the guest's rotation asked for.
                val r = this@DisplayActivity.rotation
                if ((r - drawn) % 2 != 0 && (w > h) == (r % 2 == 1)) drawTurned()
                layoutGuest(w, h)
                super.onMeasure(widthMeasureSpec, heightMeasureSpec)
            }
        }
        root.setBackgroundColor(Color.BLACK)
        root.addView(surface, FrameLayout.LayoutParams(0, 0))
        setContentView(root)
        thread(name = "nb-apps-warm") { PanelAppsCache.warm(applicationContext) }
        // Where Android hands Back to the back dispatcher rather than as a
        // key (targetSdk 36 on Android 16 and later), it is the guest's Back
        // too, or closes the menu; never this activity's own finish.
        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                if (menuOpen) showMenu(false) else menuActions.guestKey(GuestKeys.BACK)
            }
        })
        // Over the guest; touches outside the handle and the open menu go through.
        root.addView(
            ComposeView(this).apply {
                setContent {
                    NestboxTheme {
                        if (hudEnabled && shown != null) FpsDisplayOverlay(hudFps, hudCpu)
                        DisplayMenu(
                            menuOpen, { open -> showMenu(open) },
                            menuState.copy(
                                fps = hudFps, gpu = shown?.gpu == true, rendered = shown?.rendered == true,
                                containerId = containerId ?: "",
                                installingApp = phoneInstalling, installedApps = phoneInstalled,
                            ),
                            menuActions,
                        )
                        if (statsOpen) {
                            val s = shown
                            VmStatsDialog(
                                StatsHeader(menuState.name, menuState.androidApi, menuState.screen, s?.gpu),
                                sampler = { VmStats.sample(this@DisplayActivity, containerId?.let { VmClient.slotOf(it) } ?: 0) },
                                onDismiss = { statsOpen = false },
                            )
                        }
                        installFailure?.let { InstallFailedDialog(it) { installFailure = null } }
                    }
                }
            },
            FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT),
        )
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
     * Recents buttons (`qemu.hw.mainkeys=0`, set by nb-run). Called while the
     * window is measured.
     */
    private fun layoutGuest(w: Int, h: Int) {
        if (w <= 0 || h <= 0) return
        val nw = shown?.width?.takeIf { it > 0 } ?: guestWidth.takeIf { it > 0 } ?: Vm.WIDTH
        val nh = shown?.height?.takeIf { it > 0 } ?: guestHeight.takeIf { it > 0 } ?: Vm.HEIGHT
        // Turned a quarter, the guest's screen is as wide as it was high.
        val (gw0, gh0) = if (drawn % 2 == 1) Pair(nh, nw) else Pair(nw, nh)
        val scale = minOf(w.toFloat() / gw0, h.toFloat() / gh0)
        val (gw, gh) = Pair((gw0 * scale).toInt(), (gh0 * scale).toInt())
        val sl = surface.layoutParams as FrameLayout.LayoutParams
        val newSurface = FrameLayout.LayoutParams(gw, gh).apply {
            leftMargin = (w - gw) / 2
            topMargin = (h - gh) / 2
        }
        if (!same(sl, newSurface)) surface.layoutParams = newSurface
    }

    private fun same(a: FrameLayout.LayoutParams, b: FrameLayout.LayoutParams) =
        a.width == b.width && a.height == b.height && a.leftMargin == b.leftMargin && a.topMargin == b.topMargin

    override fun onStart() {
        super.onStart()
        VmClient.withService(this, containerId = containerId) { _ ->
            if (isFinishing || isDestroyed) return@withService
            // Without a phone in the intent (the test driver's DISPLAY): the
            // first one running.
            val id = containerId ?: VmClient.refresh().firstOrNull { it.state != VmState.STOPPED }?.containerId
            containerId = id
            val s = id?.let { VmClient.refresh(it) }
            if (id == null || s == null || (s.state != VmState.STARTING && s.state != VmState.RUNNING)) {
                Toast.makeText(this, getString(R.string.display_guest_not_running), Toast.LENGTH_SHORT).show()
                finishAndRemoveTask()
                return@withService
            }
            try {
                link = GuestLink.connect(Vm.hostSocket(this, id))
            } catch (e: IOException) {
                Log.w(Vm.TAG, "no guest to show", e)
                Toast.makeText(this, getString(R.string.display_guest_not_running), Toast.LENGTH_SHORT).show()
                finishAndRemoveTask()
                return@withService
            }
            shown = s
            guestWidth = s.width
            guestHeight = s.height
            loadMenuState(id)
            startHudSampling()
            // Readings only while the guest is shown (sensors.md).
            sensors = SensorBridge.start(this, File(Vm.containerDir(this, id), "run/sensors"))
            vsync = HostVsync.of(this, id)?.also { it.start() }
            requested = -1
            // Held at the guest's orientation from the start: turning the
            // phone must not turn this activity, only ask the guest
            // (otherwise a guest that stays upright was turned with the
            // phone and shown small between black bars).
            followFromStart()
            watchRotation(id)
            getSystemService(DisplayManager::class.java)?.registerDisplayListener(displayListener, main)
            main.postDelayed(pollRotation, ROTATION_POLL_MS)
            startOrientationListener()
            // For the size just learned: until then it was the 16:9 default.
            surface.requestLayout()
            present()
        }
    }

    override fun onStop() {
        main.removeCallbacks(pollRotation)
        main.removeCallbacks(drawAnyway)
        getSystemService(DisplayManager::class.java)?.unregisterDisplayListener(displayListener)
        rotationWatch?.stopWatching()
        rotationWatch = null
        hudJob?.cancel()
        hudJob = null
        hudFps = -1
        hudCpu = -1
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
        sensors?.close()
        sensors = null
        vsync?.stop()
        vsync = null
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
        val id = containerId ?: return
        val s = VmClient.refresh(id)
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
        guestWidth = s.width
        guestHeight = s.height
        requested = -1
        followFromStart()
        surface.requestLayout()
        present()
    }

    /** Starts showing guest frames if there is a guest and a surface. */
    private fun present() {
        val l = link ?: return
        val s = shown ?: return
        val holder = surface.holder
        val frame = holder.surfaceFrame
        if (!holder.surface.isValid || frame.width() <= 0 || frame.height() <= 0) return
        if (s.rendered) {
            if (!gpuAttached) {
                // The renderer turns the frame clockwise; the guest's
                // rotation turns it counterclockwise.
                val degrees = (360 - 90 * drawn) % 360
                gpuToken = VmClient.attachSurface(s.containerId ?: return, holder.surface, frame.width(), frame.height(), degrees)
                gpuAttached = gpuToken != 0
                if (!gpuAttached) Log.e(Vm.TAG, "the renderer did not take the display surface")
            }
        } else if (presenter == null) {
            val debuggable = applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0
            presenter = SoftwarePresenter(l, holder.surface, debuggable).also {
                it.rotation = drawn
                it.start()
            }
        }
    }

    /**
     * Reads the guest screen's rotation and, when it changed, asks for the
     * same of this activity; [drawTurned] does the rest. Only
     * for guests whose screen is upright in its natural position, like the
     * phone's (the default 720x1280); a guest with a landscape screen is
     * shown as before.
     */
    private fun readGuestRotation() {
        val r = guestRotation() ?: return
        if (r == rotation) return
        Log.i(Vm.TAG, "guest rotation $r")
        follow(r)
    }

    /** The guest screen's rotation, or null if it is not known or not followed. */
    private fun guestRotation(): Int? {
        val s = shown ?: return null
        val id = s.containerId ?: return null
        if (s.width > s.height) return null
        return try {
            GuestFiles.rotationFile(this, id).readText().trim().toInt().takeIf { it in 0..3 }
        } catch (_: Exception) {
            null
        }
    }

    /** Takes the guest's rotation as the display opens; portrait until the guest says otherwise. */
    private fun followFromStart() {
        val s = shown ?: return
        if (s.width > s.height) {
            rotation = 0
            drawn = 0
            return
        }
        // No picture to keep in its place yet.
        follow(guestRotation() ?: 0)
        drawTurned()
    }

    private fun follow(r: Int) {
        rotation = r
        requestedOrientation = when (r) {
            1 -> ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE
            2 -> ActivityInfo.SCREEN_ORIENTATION_REVERSE_PORTRAIT
            3 -> ActivityInfo.SCREEN_ORIENTATION_REVERSE_LANDSCAPE
            else -> ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
        }
        // Where the phone does not turn (a window beside another one, some
        // tablets), the picture does.
        main.removeCallbacks(drawAnyway)
        if (rotation != drawn) main.postDelayed(drawAnyway, TURN_WAIT_MS)
    }

    /**
     * Draws the picture for the guest's rotation. Called once this phone's
     * display has turned the same way, so that the picture does not move on
     * the glass.
     */
    private fun drawTurned() {
        if (rotation == drawn) return
        main.removeCallbacks(drawAnyway)
        val sameShape = (rotation - drawn) % 2 == 0
        drawn = rotation
        // Another shape: the surface is laid out again and attached again with
        // the new rotation (surfaceChanged).
        surface.requestLayout()
        if (sameShape) {
            unpresent()
            present()
        }
    }

    /** NestboxDisplay renames a new file into place: read it at once, not at the next poll. */
    private fun watchRotation(id: String) {
        val file = GuestFiles.rotationFile(this, id)
        @Suppress("DEPRECATION")
        rotationWatch = object : FileObserver(file.parent, MOVED_TO) {
            override fun onEvent(event: Int, path: String?) {
                if (path == file.name) main.post { readGuestRotation() }
            }
        }.also { it.startWatching() }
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
            containerId?.let { VmClient.detachSurface(it, gpuToken) }
            gpuAttached = false
        }
    }

    /** The virtual phone's name and version, for the menu. */
    private fun loadMenuState(id: String) {
        thread(name = "nb-menu") {
            val c = Library.containers(filesDir).firstOrNull { it.id == id } ?: return@thread
            runOnUiThread {
                val version = runCatching { packageManager.getPackageInfo(packageName, 0).versionName }.getOrNull().orEmpty()
                menuState = DisplayMenuState(c.name, c.androidApi, c.screen, fpsHud = hudEnabled, appVersion = version)
                // The phone's name in the recent apps.
                @Suppress("DEPRECATION")
                setTaskDescription(ActivityManager.TaskDescription(c.name))
            }
        }
    }

    /**
     * Samples the guest's frame counter (the same counter for the GPU and
     * the software renderer: docs/specs/display-input.md section 2) and
     * the guest's CPU once a second: for the FPS display over the guest,
     * and for the Live FPS row while the card is open. Does nothing while
     * the display is off or when neither is needed.
     */
    private fun startHudSampling() {
        hudJob?.cancel()
        hudJob = null
        if (!hudEnabled && !menuOpen) {
            hudFps = -1
            hudCpu = -1
            return
        }
        hudJob = lifecycleScope.launch {
            val sampler = FpsHud.CpuSampler()
            var lastFrames = link?.frames() ?: 0
            var lastAt = SystemClock.elapsedRealtime()
            while (isActive) {
                delay(1000)
                val l = link ?: continue
                val frames = runCatching { l.frames() }.getOrNull() ?: continue
                val now = SystemClock.elapsedRealtime()
                val elapsed = now - lastAt
                if (elapsed > 0) {
                    hudFps = (((frames - lastFrames).toLong() * 1000 / elapsed).toInt()).coerceAtLeast(0)
                }
                lastFrames = frames
                lastAt = now
                val id = containerId ?: continue
                val slot = VmClient.slotOf(id) ?: 0
                val sample = withContext(Dispatchers.IO) {
                    runCatching { VmStats.sample(this@DisplayActivity, slot) }.getOrNull()
                }
                if (sample != null) {
                    val pct = sampler.sample(sample)
                    if (pct >= 0) hudCpu = pct
                }
            }
        }
    }

    /**
     * Saves what the guest shows as a PNG in the phone's Pictures/Nestbox
     * (MediaStore: no permission needed). The surface is the guest's frame,
     * upright, without the menu over it.
     */
    private fun screenshot() {
        val w = surface.width
        val h = surface.height
        if (w <= 0 || h <= 0 || !surface.holder.surface.isValid) return toast(getString(R.string.display_nothing_to_capture))
        val bitmap = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
        val name = menuState.name.ifEmpty { "virtual phone" }
        try {
            PixelCopy.request(surface, bitmap, { result ->
                if (result != PixelCopy.SUCCESS) {
                    bitmap.recycle()
                    toast(getString(R.string.display_screenshot_failed))
                    return@request
                }
                thread(name = "nb-screenshot") {
                    val text = try {
                        saveScreenshot(bitmap, name)
                        getString(R.string.display_screenshot_saved)
                    } catch (e: Exception) {
                        Log.w(Vm.TAG, "screenshot not saved", e)
                        getString(R.string.display_screenshot_not_saved, e.message)
                    } finally {
                        bitmap.recycle()
                    }
                    runOnUiThread { toast(text) }
                }
            }, main)
        } catch (e: IllegalArgumentException) {
            bitmap.recycle()
            toast(getString(R.string.display_screenshot_failed))
        }
    }

    private fun saveScreenshot(bitmap: Bitmap, name: String) {
        val stamp = SimpleDateFormat("yyyyMMdd-HHmmss", Locale.ROOT).format(Date())
        val safe = name.replace(Regex("[^A-Za-z0-9._-]+"), "-").trim('-').ifEmpty { "phone" }
        val values = ContentValues().apply {
            put(MediaStore.Images.Media.DISPLAY_NAME, "nestbox-$safe-$stamp.png")
            put(MediaStore.Images.Media.MIME_TYPE, "image/png")
            put(MediaStore.Images.Media.RELATIVE_PATH, "Pictures/Nestbox")
            put(MediaStore.Images.Media.IS_PENDING, 1)
        }
        val uri = contentResolver.insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values)
            ?: throw IOException(getString(R.string.display_no_place))
        try {
            contentResolver.openOutputStream(uri)?.use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
                ?: throw IOException(getString(R.string.display_cannot_write))
            contentResolver.update(uri, ContentValues().apply { put(MediaStore.Images.Media.IS_PENDING, 0) }, null, null)
        } catch (e: Exception) {
            contentResolver.delete(uri, null, null)
            throw e
        }
    }

    private fun toast(text: String) = Toast.makeText(this, text, Toast.LENGTH_SHORT).show()

    /** The phone's clipboard to the guest, if it changed (card X3). */
    private fun offerClip() {
        val id = containerId ?: return
        ClipSync.newPhoneClip(this, id)?.let { VmClient.offerClipboard(id, it) }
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
                val (nu, nv) = when (drawn) {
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
        // With the menu open, the phone's Back closes it, and every other key
        // belongs to the card (the search box), never to the guest behind it.
        if (menuOpen) {
            if (event.keyCode == KeyEvent.KEYCODE_BACK) {
                if (event.action == KeyEvent.ACTION_UP) showMenu(false)
                return true
            }
            return super.dispatchKeyEvent(event)
        }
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
        // The surface is the guest's frame, sized to it: keep what it shows
        // for the card (display-input.md section 12).
        shown?.containerId?.let { LastScreen.copy(this, it, surface, android.graphics.Rect(0, 0, surface.width, surface.height)) }
        super.onPause()
    }

    companion object {
        private const val ROTATION_POLL_MS = 250L
        private const val TURN_WAIT_MS = 1000L
        private const val SCHEME = "nestbox-phone"

        /** Opens [containerId]'s display, in that phone's own task. */
        fun intent(context: Context, containerId: String): Intent =
            Intent(context, DisplayActivity::class.java).setData(Uri.fromParts(SCHEME, containerId, null))

        private fun containerOf(intent: Intent?): String? =
            intent?.data?.takeIf { it.scheme == SCHEME }?.schemeSpecificPart
    }
}
