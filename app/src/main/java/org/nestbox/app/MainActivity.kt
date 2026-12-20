package org.nestbox.app

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.OpenableColumns
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.enableEdgeToEdge
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlin.concurrent.thread

/**
 * The app's home screen (cards K4, K5): virtual phones (containers) with
 * start, open, stop and delete, creating one from a ROM, and the ROMs with
 * import from a file or a download. The work happens in the `:vm` process
 * ([VmService], [VmJobs]); this screen asks for it and shows its progress.
 */
class MainActivity : ComponentActivity() {
    /** What the last import read from, to repeat it after a confirmation. */
    private sealed class Source {
        data class File(val uri: Uri) : Source()
        data class Url(val url: String) : Source()
    }

    private var lastSource: Source? = null

    /** The first problem the phone check finds (card K6). */
    private var checkProblem by mutableStateOf<String?>(null)

    override fun onResume() {
        super.onResume()
        // Cheap: no root or Shizuku here, only what the app may read.
        thread(name = "nb-checks") {
            val failing = DeviceChecks.evaluate(DeviceProbe.facts(this))
                .firstOrNull { it.state == DeviceChecks.State.FAIL }
            runOnUiThread { checkProblem = failing?.let { "${it.title}: ${it.detail}" } }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        if (savedInstanceState == null && !DeviceProbe.seen(this)) {
            startActivity(Intent(this, ChecksActivity::class.java).putExtra(ChecksActivity.EXTRA_FIRST_RUN, true))
        }
        if (Build.VERSION.SDK_INT >= 33 &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            // The guest runs in a foreground service, whose notification is
            // the user's way back to it.
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
        }
        VmClient.bind(this)
        setContent {
            NestboxTheme {
                Surface(modifier = Modifier.fillMaxSize()) {
                    val statuses by VmClient.slots.collectAsState()
                    val job by VmClient.job.collectAsState()
                    var state by remember { mutableStateOf(HomeState()) }
                    var dismissedJob by remember { mutableStateOf<VmClient.Job?>(null) }
                    var installStatus by remember { mutableStateOf<Pair<String, String>?>(null) }
                    var installInto by remember { mutableStateOf<String?>(null) }
                    var updateChecking by remember { mutableStateOf(false) }
                    var update by remember { mutableStateOf<Updates.Result?>(null) }
                    val scope = rememberCoroutineScope()
                    val appVersion = remember { packageManager.getPackageInfo(packageName, 0).versionName ?: "" }

                    // Re-read the library whenever a job ends, and count sizes.
                    LaunchedEffect(job.state, job.kind) {
                        val (containers, roms) = withContext(Dispatchers.IO) {
                            Library.containers(filesDir) to Library.roms(filesDir)
                        }
                        state = state.copy(containers = containers, roms = roms)
                        val sizes = withContext(Dispatchers.IO) {
                            containers.associate { it.id to Library.treeBytes(Vm.containerDir(this@MainActivity, it.id)) }
                        }
                        state = state.copy(sizes = sizes)
                    }

                    val pickApk = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
                        val id = installInto
                        if (uri == null || id == null) return@rememberLauncherForActivityResult
                        installStatus = id to "Installing…"
                        scope.launch {
                            val outcome = withContext(Dispatchers.IO) { ApkInstaller.install(this@MainActivity, uri, id) }
                            installStatus = id to when (outcome) {
                                is ApkInstaller.Outcome.Installed -> "Installed ${outcome.label}. It is in the virtual phone's app list."
                                is ApkInstaller.Outcome.Failed -> "Not installed: ${outcome.reason}"
                            }
                        }
                    }
                    val pickRom = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
                        if (uri != null) runImport(Source.File(uri), allowUnsigned = false)
                    }

                    val actions = remember {
                        object : HomeActions {
                            override fun start(containerId: String) {
                                val gpu = Library.settings(Vm.containerDir(this@MainActivity, containerId)).gpu
                                when (VmClient.start(containerId, gpu)) {
                                    VmClient.Start.STARTED, VmClient.Start.ALREADY_RUNNING -> {}
                                    VmClient.Start.NO_SLOT -> toast(
                                        "Nestbox runs up to ${VmSlots.COUNT} virtual phones at once. Stop one to start this one.",
                                    )
                                    VmClient.Start.FAILED -> toast("It could not be started.")
                                }
                            }

                            override fun stop(containerId: String) = VmClient.stop(containerId)

                            override fun open(containerId: String) {
                                startActivity(DisplayActivity.intent(this@MainActivity, containerId))
                            }

                            override fun installApp(containerId: String) {
                                installInto = containerId
                                // Some file managers label APKs as plain binary data.
                                pickApk.launch(arrayOf("application/vnd.android.package-archive", "application/octet-stream"))
                            }

                            override fun create(romId: String, name: String, screen: Library.Screen) {
                                if (!VmClient.createContainer(romId, name, screen)) toast("It could not be created.")
                            }

                            override fun delete(containerId: String) {
                                if (!VmClient.deleteContainer(containerId)) toast("Stop it before deleting it.")
                            }

                            override fun importFile() = pickRom.launch(arrayOf("*/*"))

                            override fun importUrl(url: String) = runImport(Source.Url(url), allowUnsigned = false)

                            override fun deleteRom(romId: String) {
                                if (!VmClient.deleteRom(romId)) toast("It could not be deleted.")
                            }

                            override fun confirmUnsigned() {
                                lastSource?.let { runImport(it, allowUnsigned = true) }
                            }

                            override fun dismissJob() {
                                dismissedJob = VmClient.job.value
                            }

                            override fun openChecks() {
                                startActivity(Intent(this@MainActivity, ChecksActivity::class.java))
                            }

                            override fun openSettings(containerId: String) {
                                startActivity(
                                    Intent(this@MainActivity, SettingsActivity::class.java)
                                        .putExtra(SettingsActivity.EXTRA_CONTAINER, containerId),
                                )
                            }

                            override fun openLicences() {
                                startActivity(Intent(this@MainActivity, LicencesActivity::class.java))
                            }

                            override fun checkUpdates() {
                                updateChecking = true
                                scope.launch {
                                    update = withContext(Dispatchers.IO) {
                                        val app = packageManager.getPackageInfo(packageName, 0).versionName ?: "0"
                                        val rom = Library.roms(filesDir).firstOrNull { it.id == Updates.ROM_ID }?.buildVersion
                                        Updates.check(app, rom)
                                    }
                                    updateChecking = false
                                }
                            }

                            override fun dismissUpdate() {
                                update = null
                            }

                            override fun openPage(url: String) {
                                try {
                                    startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
                                } catch (_: android.content.ActivityNotFoundException) {
                                    toast("No browser to open $url")
                                }
                            }
                        }
                    }
                    // Which cards have a last screen: again whenever a guest
                    // starts or stops (the picture is kept as it stops).
                    val lastScreens by produceState(emptySet<String>(), state.containers, statuses) {
                        value = withContext(Dispatchers.IO) {
                            state.containers.filter { LastScreen.file(this@MainActivity, it.id).exists() }.map { it.id }.toSet()
                        }
                    }
                    HomeScreen(
                        state.copy(
                            statuses = statuses,
                            job = job,
                            jobDismissed = dismissedJob == job,
                            installStatus = installStatus,
                            checkProblem = checkProblem,
                            hostScreen = Library.Screen.host(this@MainActivity),
                            host32Bit = Vm.host32Bit,
                            canTranslate32 = Vm.canTranslate32(this@MainActivity),
                            updateChecking = updateChecking,
                            update = update,
                            lastScreens = lastScreens,
                            appVersion = appVersion,
                        ),
                        actions,
                        preview = { id -> GuestPreview(VmClient.statusOf(statuses, id), onOpen = { actions.open(id) }) },
                        lastScreen = { id -> LastScreenImage(id, refresh = VmClient.statusOf(statuses, id).state) },
                        stats = { c, dismiss ->
                            VmStatsDialog(
                                StatsHeader(c.name, c.androidApi, c.screen, VmClient.statusOf(statuses, c.id).gpu, state.sizes[c.id]),
                                sampler = { VmStats.sample(this@MainActivity, VmClient.slotOf(c.id) ?: 0) },
                                onDismiss = dismiss,
                            )
                        },
                    )
                }
            }
        }
    }

    private fun toast(text: String) = Toast.makeText(this, text, Toast.LENGTH_SHORT).show()

    /** Hands the package to the `:vm` process, which reads it itself. */
    private fun runImport(source: Source, allowUnsigned: Boolean) {
        lastSource = source
        val started = when (source) {
            is Source.Url -> VmClient.downloadRom(source.url, allowUnsigned)
            is Source.File -> {
                val pfd = try {
                    contentResolver.openFileDescriptor(source.uri, "r")
                } catch (e: Exception) {
                    toast("The file could not be opened: ${e.message}")
                    return
                } ?: return
                val size = contentResolver.query(source.uri, arrayOf(OpenableColumns.SIZE), null, null, null)
                    ?.use { if (it.moveToFirst()) it.getLong(0) else 0L } ?: 0L
                pfd.use { VmClient.importRom(it, size, allowUnsigned) }
            }
        }
        if (!started) toast("Another task is running, or the address is not https.")
    }
}
