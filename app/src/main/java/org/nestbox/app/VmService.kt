package org.nestbox.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.os.RemoteCallbackList
import android.util.Log
import android.view.Surface
import org.nestbox.app.ipc.IVmCallback
import org.nestbox.app.ipc.IVmService
import org.nestbox.app.ipc.JobStatus
import org.nestbox.app.ipc.VmStatus
import java.io.File
import kotlin.concurrent.thread

/**
 * A slot's service (docs/specs/host-ipc.md, [VmSlots]): runs one container's
 * supervisor (`libnb_run.so run --boot`) as a child process and everything
 * that lives as long as the guest (renderer, audio, clipboard), in a
 * process of its own. The UI binds every slot through [IVmService]; the
 * notification and the PC-side driver use the intents in [ACTION_START]
 * and [ACTION_STOP]. Slot 0 also runs the jobs ([VmJobs]).
 */
open class VmService : Service() {
    override fun attachBaseContext(newBase: Context) {
        super.attachBaseContext(AppLanguageStore.wrap(newBase))
    }

    companion object {
        const val ACTION_START = "org.nestbox.app.START"
        const val ACTION_STOP = "org.nestbox.app.STOP"

        /** Debuggable builds: the renderer's next frame to `renderer-shot.raw` in the container (card G11). */
        const val ACTION_SHOT = "org.nestbox.app.SHOT"

        /** Debuggable builds: the phone's sensors for the guest without a display, until it stops (tools/gametest.py). */
        const val ACTION_SENSORS = "org.nestbox.app.SENSORS"

        /** Internal: a job (VmJobs) started; go to the foreground for it. */
        private const val ACTION_JOB = "org.nestbox.app.JOB"

        /**
         * String, default [Vm.DEFAULT_CONTAINER]: the container to start. With
         * STOP and SHOT, the container they are for: a slot running another
         * one ignores them ([VmSlots.sendToAll]).
         */
        const val EXTRA_CONTAINER = "container"

        /** Boolean, default true: render the guest with the phone's GPU. */
        const val EXTRA_GPU = "gpu"
        /** Set by [IVmService.start]: the machine is already STARTING. */
        private const val EXTRA_FROM_BINDER = "fromBinder"
        private const val CHANNEL = "nb-vm"
        private const val NOTIFICATION = 2
        private const val BOOT_POLL_MS = 2000L
        private const val STOP_GRACE_MS = 10_000L

        fun toParcel(s: VmStateMachine.Status) = VmStatus().apply {
            state = s.state
            containerId = s.containerId
            gpu = s.gpu
            rendered = s.rendered
            error = s.error
            width = s.width
            height = s.height
        }
    }

    /** Which slot this is ([VmSlots]). */
    open val slot: Int get() = 0

    /** Its notification: one per slot. */
    private val notificationId get() = NOTIFICATION + slot

    /** The running phone's name, for the notification. */
    @Volatile
    private var guestName: String? = null

    private val lock = Any()
    private val machine = VmStateMachine()
    private var process: Process? = null

    /** The guest's logcat that [GuestCrashes] reads while the guest runs. */
    @Volatile
    private var crashLog: Process? = null
    private val callbacks = RemoteCallbackList<IVmCallback>()
    private val main = Handler(Looper.getMainLooper())

    /** The last start handled (main thread), for [finish]'s stopSelf. */
    private var lastStartId = 0

    /** [ACTION_SENSORS]'s, main thread. */
    private var testSensors: SensorBridge? = null
    private lateinit var jobs: VmJobs

    override fun onCreate() {
        super.onCreate()
        jobs = VmJobs(this, ::publishJob)
    }

    /** A job changed: tell every UI, update the notification. Any thread. */
    private fun publishJob(j: JobStatus) {
        synchronized(callbacks) {
            val n = callbacks.beginBroadcast()
            for (i in 0 until n) {
                try {
                    callbacks.getBroadcastItem(i).onJob(j)
                } catch (_: Exception) {
                }
            }
            callbacks.finishBroadcast()
        }
        main.post {
            if (jobs.busy) {
                getSystemService(NotificationManager::class.java).notify(notificationId, notification())
            } else if (synchronized(lock) { machine.status.state } == VmState.STOPPED) {
                finish()
            } else {
                getSystemService(NotificationManager::class.java).notify(notificationId, notification())
            }
        }
    }

    /** Keeps the process in the foreground while a job just started runs. */
    private fun jobStarted(started: Boolean): Boolean {
        if (started) startForegroundService(Intent(this, javaClass).setAction(ACTION_JOB))
        return started
    }

    private val binder = object : IVmService.Stub() {
        /** The display surface's owner (attachSurface's token); 0: none. */
        private var surfaceToken = 0
        private val surfaceLock = Any()

        override fun apiVersion() = IVmService.API_VERSION

        override fun status(): VmStatus = synchronized(lock) { toParcel(machine.status) }

        override fun start(containerId: String, gpu: Boolean): Boolean {
            if (!Vm.isInstalled(this@VmService, containerId)) return false
            val screen = Library.screen(Vm.containerDir(this@VmService, containerId))
            synchronized(lock) {
                if (machine.status.state != VmState.STOPPED) return false
                // Not if another slot runs it, or it is being deleted.
                if (!ContainerLock.acquire(this@VmService, containerId)) return false
                if (!machine.start(containerId, gpu, screen.width, screen.height)) {
                    ContainerLock.release(containerId)
                    return false
                }
            }
            guestName = nameOf(containerId)
            publish()
            // Makes the service a started foreground service that outlives
            // the binding; onStartCommand launches the supervisor.
            startForegroundService(
                // this@VmService's class: inside the binder, javaClass is the binder's.
                Intent(this@VmService, this@VmService.javaClass).setAction(ACTION_START)
                    .putExtra(EXTRA_CONTAINER, containerId).putExtra(EXTRA_GPU, gpu)
                    .putExtra(EXTRA_FROM_BINDER, true),
            )
            return true
        }

        override fun rendererFits(containerId: String, gpu: Boolean): Boolean {
            val dir = Vm.containerDir(this@VmService, containerId)
            // Before Android 8 a guest without the GPU draws by itself.
            if (!gpu && Library.containerApi(dir) < 26) return true
            val cpu = !gpu || wantsCpu(dir)
            return Renderer.fits(cpu, angle = !cpu && angleFor(dir))
        }

        override fun stop() {
            main.post { stopGuest() }
        }

        override fun addCallback(callback: IVmCallback) {
            callbacks.register(callback)
            try {
                callback.onStatus(status())
                callback.onJob(jobs.status())
            } catch (_: Exception) {
            }
        }

        override fun removeCallback(callback: IVmCallback) {
            callbacks.unregister(callback)
        }

        override fun attachSurface(surface: Surface, width: Int, height: Int, rotation: Int): Int {
            val s = synchronized(lock) { machine.status }
            if (!s.rendered || s.state == VmState.STOPPED || s.state == VmState.STOPPING) return 0
            AudioOut.userReturned()
            synchronized(surfaceLock) {
                val taken = Renderer.setSurface(surface, width, height, s.width, s.height, rotation)
                // The renderer has its own reference. This one, a copy the
                // call brought, would keep the window connected after the
                // renderer lets go of it, until the garbage collector ran:
                // SwiftShader's next attach could then draw nothing.
                surface.release()
                if (!taken) return 0
                surfaceToken += 1
                return surfaceToken
            }
        }

        override fun detachSurface(token: Int) {
            synchronized(surfaceLock) {
                if (token != surfaceToken) return
                Renderer.setSurface(null, 0, 0, 0, 0, 0)
                surfaceToken += 1
            }
        }

        override fun offerClipboard(text: String) {
            ClipSync.offerText(text)
        }

        // Jobs run in slot 0 only: one at a time.
        override fun importRom(pkg: ParcelFileDescriptor, size: Long, allowUnsigned: Boolean) =
            slot == 0 && jobStarted(jobs.importRom(pkg, allowUnsigned))

        override fun downloadRom(url: String, allowUnsigned: Boolean) = slot == 0 && jobStarted(jobs.downloadRom(url, allowUnsigned))

        override fun createContainer(romId: String, name: String, width: Int, height: Int, dpi: Int) =
            slot == 0 && jobStarted(jobs.createContainer(romId, name, Library.Screen(width, height, dpi)))

        override fun deleteContainer(containerId: String) = slot == 0 && jobStarted(jobs.deleteContainer(containerId))

        override fun deleteRom(romId: String) = slot == 0 && jobStarted(jobs.deleteRom(romId))

        override fun job(): JobStatus = jobs.status()

        override fun pid() = android.os.Process.myPid()

        override fun memoryKb() = android.os.Debug.getPss()
    }

    override fun onBind(intent: Intent?): IBinder = binder

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        lastStartId = startId
        // Every start goes to the foreground first, a stop request included:
        // a service started with startForegroundService that stops without
        // having called startForeground gets the whole app process killed.
        goForeground()
        if (intent?.action == ACTION_JOB) {
            if (!jobs.busy && synchronized(lock) { machine.status.state } == VmState.STOPPED) finish()
            return START_NOT_STICKY
        }
        // STOP, SHOT and SENSORS for a container another slot runs (VmSlots.sendToAll).
        val forOther = intent?.getStringExtra(EXTRA_CONTAINER)?.let { want ->
            synchronized(lock) { machine.status.let { it.state == VmState.STOPPED || it.containerId != want } }
        } ?: false
        if (intent?.action in setOf(ACTION_STOP, ACTION_SHOT, ACTION_SENSORS) && forOther) {
            if (!jobs.busy && synchronized(lock) { machine.status.state } == VmState.STOPPED) finish()
            return START_NOT_STICKY
        }
        if (intent?.action == ACTION_STOP) {
            stopGuest()
            return START_NOT_STICKY
        }
        if (intent?.action == ACTION_SHOT) {
            val id = intent.getStringExtra(EXTRA_CONTAINER) ?: Vm.DEFAULT_CONTAINER
            if (applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0) {
                val out = File(Vm.containerDir(this, id), "renderer-shot.raw")
                thread(name = "nb-shot") {
                    out.delete()
                    Log.i(Vm.TAG, "renderer screenshot: ${Renderer.shot(out)}")
                }
            }
            return START_NOT_STICKY
        }
        if (intent?.action == ACTION_SENSORS) {
            val id = intent.getStringExtra(EXTRA_CONTAINER) ?: Vm.DEFAULT_CONTAINER
            if (applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0 && testSensors == null) {
                testSensors = SensorBridge.start(this, File(Vm.containerDir(this, id), "run/sensors"))
            }
            return START_NOT_STICKY
        }
        val id = intent?.getStringExtra(EXTRA_CONTAINER) ?: Vm.DEFAULT_CONTAINER
        val gpu = intent?.getBooleanExtra(EXTRA_GPU, true) ?: true
        val fromBinder = intent?.getBooleanExtra(EXTRA_FROM_BINDER, false) ?: false
        val launch = synchronized(lock) {
            // From the binder the machine is already STARTING (or was
            // stopped again before this arrived); from an intent
            // (notification, nb.py) it is still STOPPED.
            if (machine.status.state == VmState.STOPPED && !fromBinder) {
                if (!Vm.isInstalled(this, id)) {
                    Log.e(Vm.TAG, "no container $id")
                    false
                } else if (!ContainerLock.acquire(this, id)) {
                    Log.e(Vm.TAG, "container $id is running in another slot, or being deleted")
                    false
                } else {
                    val screen = Library.screen(Vm.containerDir(this, id))
                    machine.start(id, gpu, screen.width, screen.height).also {
                        if (it) guestName = nameOf(id) else ContainerLock.release(id)
                    }
                }
            } else {
                machine.status.state == VmState.STARTING && process == null
            }
        }
        if (launch) {
            publish()
            // On the main thread: the supervisor's parent-death signal fires
            // when the thread that started it ends (host-ipc.md section 1).
            launch()
        } else if (synchronized(lock) { machine.status.state } == VmState.STOPPED) {
            finish()
        }
        return START_NOT_STICKY
    }

    private fun notification(): Notification {
        val s = synchronized(lock) { machine.status }
        val running = s.containerId?.takeIf { s.state != VmState.STOPPED }
        val update = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        val open = running?.let { PendingIntent.getActivity(this, 10 * slot, DisplayActivity.intent(this, it), update) }
        val stopIntent = Intent(this, javaClass).setAction(ACTION_STOP)
        running?.let { stopIntent.putExtra(EXTRA_CONTAINER, it) }
        val stop = PendingIntent.getService(this, 10 * slot + 1, stopIntent, update)
        val j = if (::jobs.isInitialized) jobs.status() else JobStatus()
        val jobTitle = if (j.state == VmJobs.RUNNING) {
            when (j.kind) {
                VmJobs.IMPORT_ROM -> getString(R.string.vm_notification_importing_rom)
                VmJobs.CREATE_CONTAINER -> getString(R.string.vm_notification_creating_phone)
                VmJobs.DELETE_CONTAINER -> getString(R.string.vm_notification_deleting_phone)
                VmJobs.DELETE_ROM -> getString(R.string.vm_notification_deleting_rom)
                else -> null
            }
        } else {
            null
        }
        val phone = guestName ?: s.containerId ?: getString(R.string.vm_default_phone)
        val title = when (s.state) {
            VmState.STARTING -> getString(R.string.vm_title_starting, phone)
            VmState.RUNNING -> getString(R.string.vm_title_running, phone)
            VmState.STOPPING -> getString(R.string.vm_title_stopping, phone)
            else -> jobTitle ?: getString(R.string.app_name)
        }
        val home = PendingIntent.getActivity(
            this, 10 * slot + 2, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE,
        )
        val b = Notification.Builder(this, CHANNEL)
            .setContentTitle(title)
            .setSmallIcon(android.R.drawable.stat_notify_sync)
            .setContentIntent(open ?: home)
            .setOngoing(true)
        if (running != null) b.setContentText(getString(R.string.menu_virtual_phone))
        if (jobTitle != null) {
            if (s.state != VmState.STOPPED) b.setSubText(jobTitle)
            if (j.total > 0) {
                b.setProgress(1000, (j.done * 1000 / j.total).toInt(), false)
            } else {
                b.setProgress(0, 0, true)
            }
        }
        if (s.state == VmState.STARTING || s.state == VmState.RUNNING) {
            b.addAction(Notification.Action.Builder(null, getString(R.string.vm_notification_stop), stop).build())
        }
        return b.build()
    }

    /**
     * [microphone]: also as a service that records (the guest's microphone,
     * audio.md); [location]: also as a service that uses the phone's
     * location (host GPS, gps.md). Android allows those types only while
     * the app is in the foreground. A type it refuses is left out and false
     * returned; the service still runs as its special use.
     */
    private fun goForeground(
        microphone: Boolean = withMicrophone,
        location: Boolean = withLocation,
    ): Boolean {
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL, getString(R.string.vm_notification_channel), NotificationManager.IMPORTANCE_LOW),
        )
        var mic = microphone
        var loc = location
        while (true) {
            var types = 0
            if (mic && Build.VERSION.SDK_INT >= 30) types = types or ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
            if (loc && Build.VERSION.SDK_INT >= 29) types = types or ServiceInfo.FOREGROUND_SERVICE_TYPE_LOCATION
            try {
                when {
                    Build.VERSION.SDK_INT >= 34 ->
                        startForeground(notificationId, notification(), ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE or types)
                    types != 0 -> startForeground(notificationId, notification(), types)
                    else -> startForeground(notificationId, notification())
                }
                if (mic != microphone || loc != location) {
                    Log.w(Vm.TAG, "foreground without microphone=$mic location=$loc")
                }
                withMicrophone = mic
                withLocation = loc
                return mic == microphone && loc == location
            } catch (e: Exception) {
                if (types == 0) throw e
                Log.w(Vm.TAG, "no foreground type for the guest (microphone=$mic location=$loc): $e")
                if (loc) loc = false else mic = false
            }
        }
    }

    /** The service runs as one that records, for the running guest. */
    private var withMicrophone = false

    /** The service runs as one that uses location, for a host-GPS guest. */
    private var withLocation = false

    /** The phone's location for a host-GPS guest (gps.md), or null. */
    private var locations: LocationBridge? = null

    /** Sends the status to every UI and the notification. */
    private fun publish() {
        val s = synchronized(lock) { machine.status }
        Log.i(Vm.TAG, "guest ${s.containerId} (slot $slot): ${VmState.name(s.state)}${s.error?.let { " ($it)" } ?: ""}")
        val p = toParcel(s)
        synchronized(callbacks) {
            val n = callbacks.beginBroadcast()
            for (i in 0 until n) {
                try {
                    callbacks.getBroadcastItem(i).onStatus(p)
                } catch (_: Exception) {
                }
            }
            callbacks.finishBroadcast()
        }
        if (s.state != VmState.STOPPED) {
            getSystemService(NotificationManager::class.java).notify(notificationId, notification())
        }
    }

    /** Starts the supervisor for the STARTING machine. Main thread. */
    private fun launch() {
        val s = synchronized(lock) { machine.status }
        val id = s.containerId ?: return
        val dir = Vm.containerDir(this, id)
        // Without nb-a32 the kernel would refuse the system's 32-bit programs
        // ("Exec format error"), and the guest would never finish starting.
        val canTranslate = Vm.canTranslate32(this)
        if (!Vm.canRun32(canTranslate) && Library.needs32Bit(Library.containerAbis(dir))) {
            Log.e(Vm.TAG, "guest $id needs 32-bit support, which this phone does not have")
            synchronized(lock) {
                machine.failedToStart(getString(R.string.vm_needs_32bit))
            }
            ContainerLock.release(id)
            publish()
            finish()
            return
        }
        val log = File(dir, "log").apply { mkdirs() }
        // The renderer has to be up before the guest's surfaceflinger asks
        // for it. On the phone's GPU if the setting allows it and the GPU can
        // run it; else on the CPU through SwiftShader (card G15), which
        // Android 8 and later need: their surfaceflinger requires OpenGL
        // ES 2, which the guest's own software renderer does not have. Older
        // guests without the GPU draw into the framebuffer themselves.
        val libDir = applicationInfo.nativeLibraryDir
        val api = Library.containerApi(dir)
        val wantCpu = wantsCpu(dir)
        // Renderer.start tries the phone's own GL driver if ANGLE fails.
        // SwiftShader remains the fallback if neither works.
        val onGpu = s.gpu && !wantCpu &&
            Renderer.start(s.width, s.height, libDir = libDir, angle = angleFor(dir)) && !Renderer.onCpu
        val rendered = onGpu ||
            ((s.gpu || api >= 26) && Renderer.start(s.width, s.height, cpu = true, libDir = libDir))
        // Debuggable builds: a `no-gles3` file in the container compares with ES 2.
        val debuggable = applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0
        val gles3 = Renderer.setGuestApi(api, gles3 = !(debuggable && File(dir, "no-gles3").exists())) && rendered
        synchronized(lock) { machine.drawing(onGpu, rendered) }
        publish()
        val driver = when {
            onGpu && Renderer.onAngle -> "the GPU (ANGLE)"
            onGpu -> "the GPU"
            rendered -> "the CPU (SwiftShader)"
            else -> "the guest's software renderer"
        }
        Log.i(Vm.TAG, "starting guest $id, rendering with $driver")
        val gpu = rendered
        val command = mutableListOf("${applicationInfo.nativeLibraryDir}/libnb_run.so", "run", dir.absolutePath, "--boot")
        if (gpu) command += "--gpu"
        if (gles3) command += "--gles3"
        if (Library.settings(dir).rootForApps) command += "--su"
        if (Library.settings(dir).blockAds) command += "--block-ads"
        // The guest's motion sensors (sensors.md): with host readings the
        // guest lists this phone's sensors; simulated readings list all three
        // kinds even on a phone that lacks some. The display delivers the
        // readings while it is shown. Off: no --sensors, the guest lists none.
        val sensors = Library.settings(dir).sensors
        if (sensors != Library.Settings.SENSORS_OFF) {
            val list = if (sensors == Library.Settings.SENSORS_SIMULATED) SensorBridge.SIMULATED_NAMES
            else SensorBridge.available(this)
            list?.let { command += listOf("--sensors", it) }
        }
        // The GPS (gps.md): simulated gets NMEA sentences for the position
        // set here; host gets the phone's location, which the app delivers
        // on run/gps. Off: no --gps, its pipe is never answered.
        val gpsSetting = Library.settings(dir)
        val hostGps = gpsSetting.gps == Library.Settings.GPS_HOST && Vm.mayLocate(this)
        if (gpsSetting.gps == Library.Settings.GPS_SIMULATED) {
            command += listOf("--gps", "${gpsSetting.gpsLat},${gpsSetting.gpsLng},${gpsSetting.gpsAlt}")
        } else if (hostGps) {
            command += "--gps-host"
        }
        // 32-bit programs under nb-a32 (arm32-translation.md section 3.8).
        if (Vm.translate32(dir, canTranslate)) {
            Log.i(Vm.TAG, "guest $id: 32-bit code runs translated")
            command += "--translate32"
        }
        // Debuggable builds: every binder transaction into supervisor.log
        // when the container has a `trace-binder` file (nb.py guest boot
        // --gpu --trace-binder).
        if (debuggable && File(dir, "trace-binder").exists()) {
            command += "--trace-binder"
        }
        // The size the machine was started with (the renderer has it too),
        // the density from the same container.json (card K8).
        val screen = Library.screen(dir).copy(width = s.width, height = s.height)
        command += listOf("--display", if (screen.isValid) screen.arg else Library.Screen.DEFAULT.arg)
        command += listOf("--", "/init", "--second-stage")
        // A socket left by a killed supervisor would be mistaken for this one's.
        Vm.glSocket(this, id).delete()
        GuestFiles.install(this, id)
        // The phone's battery as the guest's, before its healthd looks.
        BatterySync.connect(this, dir)
        NetworkSync.connect(this, dir)
        val pb = ProcessBuilder(command)
            .directory(filesDir)
            .redirectErrorStream(true)
            .redirectOutput(File(log, "supervisor.log"))
        GuestShell.environment(this, pb.environment())
        val p = try {
            pb.start()
        } catch (e: Exception) {
            Log.e(Vm.TAG, "cannot start the supervisor", e)
            BatterySync.disconnect()
            NetworkSync.disconnect()
            synchronized(lock) { machine.failedToStart(getString(R.string.vm_supervisor_failed, e)) }
            ContainerLock.release(id)
            publish()
            finish()
            return
        }
        synchronized(lock) { process = p }
        if (gpu) Renderer.connect(Vm.glSocket(this, id))
        AudioOut.connect(this, File(dir, "run/audio"), mix = Library.settings(dir).mixSound, logLevels = debuggable)
        // The guest's microphone: the phone's if the user turned it on and
        // allowed it, else silence; a test tone in debuggable builds' tests.
        val tone = if (debuggable) Vm.micTestTone(dir) else 0
        val useMic = tone == 0 && Library.settings(dir).microphone && Vm.mayRecord(this) &&
            goForeground(microphone = true)
        AudioIn.connect(File(dir, "run/mic"), useMic = useMic, toneHz = tone, logLevels = debuggable)
        // The phone's location for a host-mode guest (gps.md): like the
        // microphone it needs the permission and a foreground-service type.
        locations?.close()
        locations = null
        if (hostGps && goForeground(location = true)) {
            locations = LocationBridge.start(this, File(dir, "run/gps"))
        }
        // Off (card K7): the guest and the phone keep separate clipboards.
        if (Library.settings(dir).clipboard) ClipSync.connect(this, File(dir, "run/clip"))
        thread(name = "nb-vm-boot") { watchBoot(p, id) }
        thread(name = "nb-vm-wait") {
            val code = p.waitFor()
            Log.i(Vm.TAG, "supervisor (slot $slot) exited with $code")
            main.post { onExited(p, code) }
        }
    }

    /** Polls the guest's `sys.boot_completed` while it starts. */
    private fun watchBoot(p: Process, id: String) {
        while (true) {
            Thread.sleep(BOOT_POLL_MS)
            synchronized(lock) {
                if (process !== p || machine.status.state != VmState.STARTING) return
            }
            val r = GuestShell.run(this, listOf("/system/bin/getprop", "sys.boot_completed"), 20, id)
            if (r.exitCode == 0 && r.output.trim() == "1") {
                val changed = synchronized(lock) { process === p && machine.booted() }
                if (changed) publish()
                if (changed) {
                    // Tells the user when an app they installed closes because it
                    // does not fit this Android, not because of Nestbox.
                    GuestCrashes.watch(
                        this,
                        id,
                        alive = { synchronized(lock) { process === p && machine.status.state == VmState.RUNNING } },
                        started = { crashLog = it },
                    )
                }
                return
            }
        }
    }

    private fun onExited(p: Process, code: Int) {
        val id = synchronized(lock) {
            if (process !== p) return
            process = null
            machine.exited(code, getString(R.string.vm_stopped_by_itself, code))
            machine.status.containerId
        }
        disconnectAll()
        id?.let { ContainerLock.release(it) }
        publish()
        finish()
    }

    private fun disconnectAll() {
        crashLog?.destroy()
        crashLog = null
        Renderer.disconnect()
        AudioOut.disconnect()
        AudioIn.disconnect()
        ClipSync.disconnect()
        BatterySync.disconnect()
        NetworkSync.disconnect()
        locations?.close()
        locations = null
        withMicrophone = false
        withLocation = false
    }

    /** Main thread. SIGTERM: the supervisor kills every guest process and exits. */
    private fun stopGuest() {
        val (changed, p) = synchronized(lock) { machine.stop() to process }
        if (!changed) {
            if (synchronized(lock) { machine.status.state } == VmState.STOPPED) finish()
            return
        }
        if (p == null) {
            // Stopped before the supervisor was launched.
            val id = synchronized(lock) {
                machine.exited(0, getString(R.string.vm_stopped_by_itself, 0))
                machine.status.containerId
            }
            id?.let { ContainerLock.release(it) }
            publish()
            finish()
            return
        }
        publish()
        p.destroy()
        main.postDelayed({
            if (p.isAlive) {
                Log.w(Vm.TAG, "the supervisor did not stop in time; killing it")
                p.destroyForcibly()
            }
        }, STOP_GRACE_MS)
    }

    /** Debuggable builds: SwiftShader even with the GPU on (`nb.py guest boot --cpu-renderer`). */
    private fun wantsCpu(dir: File) = applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0 &&
        File(dir, "renderer-cpu").exists()

    /** ANGLE on a Mali GPU while this virtual phone's setting is on, whatever its Android version. */
    private fun angleFor(dir: File): Boolean =
        Renderer.angleWanted(Library.settings(dir).angle, Renderer.isMali())

    /** Nothing runs: leave the foreground; stay bound for the UI. */
    private fun finish() {
        testSensors?.close()
        testSensors = null
        if (::jobs.isInitialized && jobs.busy) return
        stopForeground(STOP_FOREGROUND_REMOVE)
        // Only if no start came after the last one handled: a plain
        // stopSelf() also ends a start that is already on its way, and the
        // service's end then killed the guest that start had just launched
        // (a STOP followed at once by a START, seen on 2026-11-29).
        stopSelf(lastStartId)
    }

    /** A container's name as the user gave it. */
    private fun nameOf(id: String): String? = try {
        Library.containers(filesDir).firstOrNull { it.id == id }?.name
    } catch (_: Exception) {
        null
    }

    override fun onDestroy() {
        testSensors?.close()
        // The service only goes away while nothing runs, or with the whole
        // process, whose death stops the supervisor anyway.
        synchronized(lock) { process }?.destroy()
        disconnectAll()
        synchronized(lock) { machine.status.containerId }?.let { ContainerLock.release(it) }
        callbacks.kill()
        super.onDestroy()
    }
}
