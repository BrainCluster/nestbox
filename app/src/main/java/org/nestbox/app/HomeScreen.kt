package org.nestbox.app

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.path
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp

/** Everything the home screen shows (cards K4, K5). */
data class HomeState(
    val containers: List<Library.Container> = emptyList(),
    /** Bytes each container takes, by id, once counted. */
    val sizes: Map<String, Long> = emptyMap(),
    val roms: List<Library.Rom> = emptyList(),
    val status: VmStateMachine.Status = VmStateMachine.Status(),
    val job: VmClient.Job = VmClient.Job(),
    /** The job's end message has been read. */
    val jobDismissed: Boolean = false,
    val installStatus: String? = null,
    /** The phone check found a problem (card K6): what it is. */
    val checkProblem: String? = null,
    /** This phone's screen, if a guest can have it (card K8): the recommended one. */
    val hostScreen: Library.Screen? = null,
    /** The update check (card R8): running, or what it found. */
    val updateChecking: Boolean = false,
    val update: Updates.Result? = null,
    /** This phone runs 32-bit code ([Library.Rom.needs32Bit] needs it). */
    val host32Bit: Boolean = true,
    /** The APK has `nb-a32`, so 32-bit code runs translated where the phone cannot run it ([Vm.canTranslate32]). */
    val canTranslate32: Boolean = false,
    /** Containers with a last screen to show ([LastScreen]). */
    val lastScreens: Set<String> = emptySet(),
) {
    /** Guests whose system has 32-bit code can start. */
    val canRun32: Boolean get() = Vm.canRun32(canTranslate32, host32Bit)

    /** They start, but their 32-bit code runs translated (slower). */
    val translates32: Boolean get() = !host32Bit && canTranslate32
}

/** What the home screen asks for; the activity does it. */
interface HomeActions {
    fun start(containerId: String)
    fun stop()
    fun open()
    fun installApp()
    fun create(romId: String, name: String, screen: Library.Screen)
    fun delete(containerId: String)
    fun importFile()
    fun importUrl(url: String)
    fun deleteRom(romId: String)
    /** Import the unsigned ROM after all. */
    fun confirmUnsigned()
    fun dismissJob()
    fun openChecks()
    fun openSettings(containerId: String)
    fun openLicences()
    /** Asks GitHub for the latest release (the user's request only). */
    fun checkUpdates()
    fun dismissUpdate()
    fun openPage(url: String)
}

/** A downward chevron, for showing and hiding a card's screen. */
private val Chevron: ImageVector = ImageVector.Builder("Chevron", 24.dp, 24.dp, 24f, 24f).apply {
    path(
        stroke = SolidColor(androidx.compose.ui.graphics.Color.Black),
        strokeLineWidth = 2f,
        strokeLineCap = StrokeCap.Round,
        strokeLineJoin = StrokeJoin.Round,
    ) {
        moveTo(6f, 9f)
        lineTo(12f, 15f)
        lineTo(18f, 9f)
    }
}.build()

fun formatBytes(b: Long): String = when {
    b >= 1L shl 30 -> "%.1f GB".format(b / (1L shl 30).toDouble())
    b >= 1L shl 20 -> "%d MB".format(b shr 20)
    else -> "%d KB".format(b shr 10)
}

/**
 * [preview]: the running guest's screen on its card (GuestPreview);
 * [lastScreen]: a stopped one's screen when last seen, by container id
 * (LastScreenImage). The activity gives them; tests leave them out.
 */
@Composable
fun HomeScreen(
    state: HomeState,
    actions: HomeActions,
    modifier: Modifier = Modifier,
    preview: @Composable () -> Unit = {},
    lastScreen: @Composable (String) -> Unit = {},
) {
    var creating by remember { mutableStateOf(false) }
    var deleting by remember { mutableStateOf<Library.Container?>(null) }
    var deletingRom by remember { mutableStateOf<Library.Rom?>(null) }
    var askingUrl by remember { mutableStateOf(false) }
    val busy = state.job.state == VmJobs.RUNNING
    val s = state.status
    // The running one first.
    val running = s.containerId.takeIf { s.state != VmState.STOPPED }
    // Cards whose screen the user opened or closed, by id: otherwise a
    // running guest's is open and a stopped one's closed. A guest that
    // starts or stops goes back to that, so stopping one closes its card.
    val screenOpen = remember { mutableStateMapOf<String, Boolean>() }
    var lastRunning by remember { mutableStateOf(running) }
    if (running != lastRunning) {
        lastRunning?.let { screenOpen.remove(it) }
        running?.let { screenOpen.remove(it) }
        lastRunning = running
    }

    LazyColumn(
        modifier = modifier.fillMaxWidth().padding(horizontal = 16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        item { Text("Nestbox", style = MaterialTheme.typography.headlineMedium, modifier = Modifier.padding(top = 16.dp)) }
        state.checkProblem?.let { problem ->
            item {
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.testTag("check-problem")) {
                    Text(problem, color = MaterialTheme.colorScheme.error, modifier = Modifier.weight(1f))
                    TextButton(onClick = actions::openChecks) { Text("Fix…") }
                }
            }
        }
        item { JobBanner(state, actions) }
        s.error?.takeIf { s.state == VmState.STOPPED }?.let { err ->
            item { Text(err, color = MaterialTheme.colorScheme.error) }
        }

        item { Text("Virtual phones", style = MaterialTheme.typography.titleMedium) }
        if (state.containers.isEmpty()) {
            item {
                Text(
                    if (state.roms.isEmpty()) "None yet. Import a ROM below, then create a virtual phone from it."
                    else "None yet.",
                )
            }
        }
        val containers = state.containers.sortedByDescending { it.id == running }
        items(containers, key = { it.id }) { c ->
            val mine = s.containerId == c.id && s.state != VmState.STOPPED
            val other = s.state != VmState.STOPPED && !mine
            Card(modifier = Modifier.fillMaxWidth().testTag("container-${c.id}")) {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    val live = mine && s.state == VmState.RUNNING
                    val hasScreen = live || (!mine && c.id in state.lastScreens)
                    val open = hasScreen && (screenOpen[c.id] ?: live)
                    if (open) {
                        Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                            if (live) preview() else lastScreen(c.id)
                        }
                    }
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        AndroidBadge(c.androidApi)
                        Column(Modifier.weight(1f)) {
                            Text(c.name, style = MaterialTheme.typography.titleMedium)
                            val rom = state.roms.firstOrNull { it.id == c.romId }?.name ?: c.romId
                            val size = state.sizes[c.id]?.let { formatBytes(it) }
                            Text(
                                listOfNotNull(
                                    when {
                                        !mine -> "Stopped"
                                        s.state == VmState.STARTING -> "Starting…"
                                        s.state == VmState.RUNNING -> "Running"
                                        else -> "Stopping…"
                                    },
                                    rom,
                                    "${c.screen.width} × ${c.screen.height}",
                                    size,
                                ).joinToString(" · "),
                                style = MaterialTheme.typography.bodyMedium,
                            )
                        }
                        if (hasScreen) {
                            IconButton(
                                onClick = { screenOpen[c.id] = !open },
                                modifier = Modifier.testTag("screen-toggle-${c.id}"),
                            ) {
                                Icon(
                                    Chevron,
                                    contentDescription = if (open) "Hide its screen" else "Show its screen",
                                    modifier = Modifier.rotate(if (open) 180f else 0f),
                                )
                            }
                        }
                    }
                    val cannotRun = c.needs32Bit && !state.canRun32
                    if (cannotRun) {
                        Text(
                            "Its system needs 32-bit support, which this phone does not have: it cannot start.",
                            color = MaterialTheme.colorScheme.error,
                            style = MaterialTheme.typography.bodyMedium,
                        )
                    } else if (c.needs32Bit && (state.translates32 || (state.canTranslate32 && c.settings.translate32))) {
                        Text(
                            "Its system's 32-bit code runs translated: slower than on a phone with 32-bit support.",
                            style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier.testTag("container-${c.id}-translated"),
                        )
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        if (mine) {
                            Button(onClick = actions::open) { Text("Open") }
                            OutlinedButton(onClick = actions::stop, enabled = s.state != VmState.STOPPING) { Text("Stop") }
                        } else {
                            Button(onClick = { actions.start(c.id) }, enabled = !other && !busy && !cannotRun) { Text("Start") }
                            OutlinedButton(onClick = { deleting = c }, enabled = !busy) { Text("Delete") }
                        }
                        TextButton(onClick = { actions.openSettings(c.id) }) { Text("Settings") }
                    }
                    if (mine && s.state == VmState.RUNNING) {
                        OutlinedButton(onClick = actions::installApp) { Text("Install app…") }
                        state.installStatus?.let { Text(it, style = MaterialTheme.typography.bodyMedium) }
                    }
                }
            }
        }
        item {
            Button(onClick = { creating = true }, enabled = state.roms.isNotEmpty() && !busy) {
                Text("New virtual phone")
            }
        }

        item { Text("ROMs", style = MaterialTheme.typography.titleMedium, modifier = Modifier.padding(top = 8.dp)) }
        if (state.roms.isEmpty()) item { Text("No ROM installed.") }
        items(state.roms, key = { "rom-" + it.id }) { r ->
            Row(
                modifier = Modifier.fillMaxWidth().testTag("rom-${r.id}"),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                AndroidBadge(r.androidApi)
                Column(Modifier.weight(1f)) {
                    Text(r.name)
                    Text(
                        listOfNotNull(
                            Library.androidVersion(r.androidApi)?.let { "Android $it" },
                            "API ${r.androidApi}",
                            if (r.verified) "verified" else "unverified",
                            formatBytes(r.bytes),
                        ).joinToString(" · "),
                        style = MaterialTheme.typography.bodySmall,
                        color = if (r.verified) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.error,
                    )
                    if (r.needs32Bit && !state.host32Bit) {
                        Text(
                            if (state.canRun32) Library.TRANSLATED_32_BIT else Library.NO_32_BIT,
                            style = MaterialTheme.typography.bodySmall,
                            color = if (state.canRun32) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.error,
                            modifier = Modifier.testTag("rom-${r.id}-32bit"),
                        )
                    }
                }
                TextButton(onClick = { deletingRom = r }, enabled = !busy) { Text("Delete") }
            }
        }
        item {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedButton(onClick = actions::importFile, enabled = !busy) { Text("Import ROM…") }
                OutlinedButton(onClick = { askingUrl = true }, enabled = !busy) { Text("Download ROM…") }
            }
        }
        item {
            Row(modifier = Modifier.padding(bottom = 24.dp)) {
                TextButton(onClick = actions::openChecks) { Text("Phone check") }
                TextButton(onClick = actions::openLicences) { Text("Licences") }
                TextButton(onClick = actions::checkUpdates, enabled = !state.updateChecking) {
                    Text(if (state.updateChecking) "Checking…" else "Check for updates")
                }
            }
        }
    }

    if (creating) {
        CreateDialog(state.roms, state.hostScreen, state.canRun32, onDismiss = { creating = false }) { romId, name, screen ->
            creating = false
            actions.create(romId, name, screen)
        }
    }
    deleting?.let { c ->
        AlertDialog(
            onDismissRequest = { deleting = null },
            title = { Text("Delete ${c.name}?") },
            text = { Text("Its apps and data are deleted for good. Files in its Shared folder stay on the phone.") },
            confirmButton = {
                TextButton(onClick = { deleting = null; actions.delete(c.id) }, modifier = Modifier.testTag("confirm-delete")) {
                    Text("Delete")
                }
            },
            dismissButton = { TextButton(onClick = { deleting = null }) { Text("Cancel") } },
        )
    }
    deletingRom?.let { r ->
        AlertDialog(
            onDismissRequest = { deletingRom = null },
            title = { Text("Delete ${r.name}?") },
            text = { Text("Virtual phones made from it keep working; new ones cannot be made from it.") },
            confirmButton = {
                TextButton(onClick = { deletingRom = null; actions.deleteRom(r.id) }, modifier = Modifier.testTag("confirm-delete")) {
                    Text("Delete")
                }
            },
            dismissButton = { TextButton(onClick = { deletingRom = null }) { Text("Cancel") } },
        )
    }
    if (askingUrl) {
        // The latest release's ROM (card R8); any other https address works.
        var url by remember { mutableStateOf(Updates.ROM_URL) }
        AlertDialog(
            onDismissRequest = { askingUrl = false },
            title = { Text("Download a ROM") },
            text = {
                OutlinedTextField(
                    value = url,
                    onValueChange = { url = it.trim() },
                    label = { Text("Package address (https)") },
                    singleLine = true,
                    modifier = Modifier.testTag("rom-url"),
                )
            },
            confirmButton = {
                TextButton(
                    enabled = url.startsWith("https://") && url.length > 8,
                    onClick = { askingUrl = false; actions.importUrl(url) },
                ) { Text("Download") }
            },
            dismissButton = { TextButton(onClick = { askingUrl = false }) { Text("Cancel") } },
        )
    }
    state.update?.let { UpdateDialog(it, busy, actions) }
    if (state.job.state == VmJobs.NEEDS_CONFIRMATION && !state.jobDismissed) {
        AlertDialog(
            onDismissRequest = actions::dismissJob,
            title = { Text("Unsigned ROM") },
            text = { Text(state.job.message ?: "This ROM is not signed.") },
            confirmButton = { TextButton(onClick = actions::confirmUnsigned) { Text("Import anyway") } },
            dismissButton = { TextButton(onClick = actions::dismissJob) { Text("Cancel") } },
        )
    }
}

/** What the update check found, with the next step it offers. */
@Composable
private fun UpdateDialog(r: Updates.Result, busy: Boolean, actions: HomeActions) {
    AlertDialog(
        onDismissRequest = actions::dismissUpdate,
        title = { Text("Updates") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.testTag("update-result")) {
                when (r) {
                    is Updates.Result.Found -> {
                        Text(
                            if (r.appUpdate) "Nestbox ${r.release.version} is available."
                            else "Nestbox is up to date (${r.release.version} is the latest).",
                        )
                        if (r.romUpdate) {
                            Text("The release's ROM" + (r.romVersion?.let { ", build $it," } ?: "") + " is newer than the one installed.")
                        } else if (r.romVersion != null) {
                            Text("The installed ROM is the latest build (${r.romVersion}).")
                        }
                    }
                    Updates.Result.NoRelease -> Text("No release has been published yet.")
                    is Updates.Result.Failed -> Text("The check failed: ${r.reason}")
                }
                Text(
                    "This asked github.com/${Updates.REPO} for its latest release; nothing else was sent.",
                    style = MaterialTheme.typography.bodySmall,
                )
            }
        },
        confirmButton = {
            Row {
                if (r is Updates.Result.Found && r.appUpdate) {
                    TextButton(onClick = { actions.openPage(r.release.page) }) { Text("Release page") }
                }
                val rom = (r as? Updates.Result.Found)?.takeIf { it.romUpdate }?.release?.romUrl
                if (rom != null) {
                    TextButton(enabled = !busy, onClick = { actions.dismissUpdate(); actions.importUrl(rom) }) {
                        Text("Download ROM")
                    }
                }
                TextButton(onClick = actions::dismissUpdate) { Text("Close") }
            }
        },
    )
}

@Composable
private fun JobBanner(state: HomeState, actions: HomeActions) {
    val j = state.job
    when (j.state) {
        VmJobs.RUNNING -> Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(
                when (j.kind) {
                    VmJobs.IMPORT_ROM -> "Importing ROM…"
                    VmJobs.CREATE_CONTAINER -> "Creating virtual phone…"
                    VmJobs.DELETE_CONTAINER -> "Deleting virtual phone…"
                    else -> "Deleting ROM…"
                },
            )
            if (j.total > 0) {
                LinearProgressIndicator(progress = { j.done.toFloat() / j.total }, modifier = Modifier.fillMaxWidth())
            } else {
                LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
            }
        }
        VmJobs.DONE, VmJobs.FAILED -> if (!state.jobDismissed && j.message != null) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    j.message,
                    color = if (j.state == VmJobs.FAILED) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.weight(1f),
                )
                Spacer(Modifier.width(8.dp))
                TextButton(onClick = actions::dismissJob) { Text("OK") }
            }
        }
    }
}

/**
 * The screens as radio buttons (card K8), tagged `screen-WxH@DPI`: this
 * phone's own screen first, marked recommended, when the guest can have
 * it ([host]), then the presets. A screen that is neither (set by hand in
 * `container.json`) is listed too, so that it stays selected.
 */
@Composable
fun ScreenChoice(selected: Library.Screen, host: Library.Screen?, onSelect: (Library.Screen) -> Unit) {
    Column {
        Text("Screen", style = MaterialTheme.typography.labelLarge)
        val options = (listOfNotNull(host) + Library.Screen.PRESETS + selected).distinct()
        for (o in options) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier.fillMaxWidth()
                    .selectable(selected = o == selected, onClick = { onSelect(o) })
                    .testTag("screen-${o.arg}"),
            ) {
                RadioButton(selected = o == selected, onClick = { onSelect(o) })
                Text(if (o == host) "This phone's screen: ${o.label} (recommended)" else o.label)
            }
        }
        Text(
            "Larger screens look sharper but are slower when the GPU is off.",
            style = MaterialTheme.typography.bodySmall,
        )
    }
}

@Composable
private fun CreateDialog(
    roms: List<Library.Rom>,
    host: Library.Screen?,
    /** Guests with 32-bit code can start here ([HomeState.canRun32]). */
    canRun32: Boolean,
    onDismiss: () -> Unit,
    onCreate: (String, String, Library.Screen) -> Unit,
) {
    var name by remember { mutableStateOf("") }
    // A ROM this phone can run first.
    var romId by remember {
        mutableStateOf((roms.firstOrNull { canRun32 || !it.needs32Bit } ?: roms.firstOrNull())?.id)
    }
    // The phone's own screen when the guest can have it.
    var screen by remember { mutableStateOf(host ?: Library.Screen.DEFAULT) }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("New virtual phone") },
        text = {
            Column(
                verticalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.verticalScroll(rememberScrollState()),
            ) {
                OutlinedTextField(
                    value = name,
                    onValueChange = { name = it.take(40) },
                    label = { Text("Name") },
                    singleLine = true,
                    modifier = Modifier.testTag("new-name"),
                )
                Text("System", style = MaterialTheme.typography.labelLarge)
                for (r in roms) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.fillMaxWidth().selectable(selected = romId == r.id, onClick = { romId = r.id }),
                    ) {
                        RadioButton(selected = romId == r.id, onClick = { romId = r.id })
                        Text(
                            r.name + (if (r.verified) "" else " (unverified)") +
                                if (r.needs32Bit && !canRun32) " (needs 32-bit, cannot start here)" else "",
                        )
                    }
                }
                ScreenChoice(screen, host) { screen = it }
            }
        },
        confirmButton = {
            TextButton(enabled = romId != null, onClick = { onCreate(romId!!, name.trim(), screen) }) { Text("Create") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}
