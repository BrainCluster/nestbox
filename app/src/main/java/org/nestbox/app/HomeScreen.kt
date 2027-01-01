package org.nestbox.app

import android.app.Activity
import android.os.Build
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.List
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Badge
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilledTonalIconButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.text.DateFormat
import java.util.Date

/** Everything the home screen shows (cards K4, K5). */
data class HomeState(
    val containers: List<Library.Container> = emptyList(),
    /** Bytes each container takes, by id, once counted. */
    val sizes: Map<String, Long> = emptyMap(),
    val roms: List<Library.Rom> = emptyList(),
    /** Each slot's guest ([VmClient.slots]): the phones that run (card P5). */
    val statuses: List<VmStateMachine.Status> = emptyList(),
    val job: VmClient.Job = VmClient.Job(),
    /** The job's end message has been read. */
    val jobDismissed: Boolean = false,
    /** The last install from the home screen: the phone, and how it went. */
    val installStatus: Pair<String, String>? = null,
    /** The phone check found a problem (card K6): what it is. */
    val checkProblem: String? = null,
    /** This phone's screen, if a guest can have it (card K8): the recommended one. */
    val hostScreen: Library.Screen? = null,
    /** The update check (card R8): running, or what it found. */
    val updateChecking: Boolean = false,
    val update: Updates.Result? = null,
    /** A newer app the check at the start found: shown as a card, not a dialog. */
    val appUpdateFound: Updates.Result.Found? = null,
    val checksOnOpen: Boolean = true,
    /** The app's own update ([AppUpdate]). */
    val appUpdate: AppUpdate.State = AppUpdate.State.Idle,
    /** The latest builds of the installed ROMs, as the last check found them. */
    val romCheck: Updates.RomCheck = Updates.RomCheck(),
    /** This phone runs 32-bit code ([Library.Rom.needs32Bit] needs it). */
    val host32Bit: Boolean = true,
    /** The APK has `nb-a32`, so 32-bit code runs translated where the phone cannot run it ([Vm.canTranslate32]). */
    val canTranslate32: Boolean = false,
    /** Containers with a last screen to show ([LastScreen]). */
    val lastScreens: Set<String> = emptySet(),
    /** The app's version, for About. */
    val appVersion: String = "",
) {
    /** Guests whose system has 32-bit code can start. */
    val canRun32: Boolean get() = Vm.canRun32(canTranslate32, host32Bit)

    /** They start, but their 32-bit code runs translated (slower). */
    val translates32: Boolean get() = !host32Bit && canTranslate32

    /** Installed ROMs with a later build in the latest release, by id, and that build. */
    val romUpdates: Map<String, String> get() = Updates.romUpdates(roms, romCheck.builds)

    /** [id]'s status ([VmClient.statusOf]). */
    fun statusOf(id: String): VmStateMachine.Status = VmStateMachine.statusOf(statuses, id)

    /** The phones that run (starting and stopping too). */
    val running: Set<String> get() = statuses.filter { it.state != VmState.STOPPED }.mapNotNull { it.containerId }.toSet()
}

/** What the home screen asks for; the activity does it. */
interface HomeActions {
    fun start(containerId: String)
    fun stop(containerId: String)
    fun open(containerId: String)
    fun installApp(containerId: String)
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
    /** Shows [HomeState.appUpdateFound] as [HomeState.update]. */
    fun showUpdate()
    fun setChecksOnOpen(on: Boolean)
    /** Downloads and installs the app's update; the phones that run are stopped. */
    fun updateApp(apk: Updates.Apk)
    fun cancelAppUpdate()
    fun openPage(url: String)
}

/** The home screen's two tabs. */
enum class HomeTab { PHONES, SYSTEMS }

const val PROJECT_PAGE = "https://github.com/${Updates.REPO}"

fun formatBytes(b: Long): String = when {
    b >= 1L shl 30 -> "%.1f GB".format(b / (1L shl 30).toDouble())
    b >= 1L shl 20 -> "%d MB".format(b shr 20)
    else -> "%d KB".format(b shr 10)
}

/**
 * The home screen (settings-logs.md section 6): a top bar with the app's
 * menu, and two tabs, the virtual phones and the systems (ROMs) they are
 * made from.
 *
 * [preview]: a running guest's screen on its card, by container id
 * (GuestPreview); [lastScreen]: a stopped one's screen when last seen
 * (LastScreenImage); [stats]: a running one's stats (VmStatsDialog).
 * The activity gives them; tests leave them out.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HomeScreen(
    state: HomeState,
    actions: HomeActions,
    modifier: Modifier = Modifier,
    preview: @Composable (String) -> Unit = {},
    lastScreen: @Composable (String) -> Unit = {},
    stats: @Composable (Library.Container, onDismiss: () -> Unit) -> Unit = { _, _ -> },
) {
    var tab by rememberSaveable { mutableStateOf(HomeTab.PHONES) }
    var creating by remember { mutableStateOf(false) }
    var about by remember { mutableStateOf(false) }
    var choosingLanguage by remember { mutableStateOf(false) }
    val busy = state.job.state == VmJobs.RUNNING

    Scaffold(
        modifier = modifier,
        topBar = {
            TopAppBar(
                title = {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        Image(painterResource(R.drawable.nestbox_logo), contentDescription = null, modifier = Modifier.size(32.dp))
                        Text(stringResource(R.string.app_name))
                    }
                },
                actions = { AppMenu(state, actions, onAbout = { about = true }, onLanguage = { choosingLanguage = true }) },
            )
        },
        bottomBar = {
            NavigationBar {
                NavigationBarItem(
                    selected = tab == HomeTab.PHONES,
                    onClick = { tab = HomeTab.PHONES },
                    icon = { Icon(NbIcons.Smartphone, contentDescription = null) },
                    label = { Text(stringResource(R.string.home_tab_phones)) },
                    modifier = Modifier.testTag("tab-phones"),
                )
                NavigationBarItem(
                    selected = tab == HomeTab.SYSTEMS,
                    onClick = { tab = HomeTab.SYSTEMS },
                    icon = {
                        val updates = state.romUpdates.size
                        BadgedBox(badge = { if (updates > 0) Badge { Text("$updates") } }) {
                            Icon(
                                NbIcons.Layers,
                                contentDescription = if (updates > 0) stringResource(R.string.updates_available) else null,
                            )
                        }
                    },
                    label = { Text(stringResource(R.string.home_tab_systems)) },
                    modifier = Modifier.testTag("tab-systems"),
                )
            }
        },
        floatingActionButton = {
            if (tab == HomeTab.PHONES && state.roms.isNotEmpty() && !busy) {
                ExtendedFloatingActionButton(
                    onClick = { creating = true },
                    icon = { Icon(Icons.Filled.Add, contentDescription = null) },
                    text = { Text(stringResource(R.string.home_new_virtual_phone)) },
                    modifier = Modifier.testTag("new-phone"),
                )
            }
        },
    ) { padding ->
        Column(Modifier.fillMaxSize().padding(padding)) {
            // Above the lists, not in them: an item added above the first
            // one shown stays out of sight.
            val j = state.job
            if (j.state == VmJobs.RUNNING ||
                (j.state in listOf(VmJobs.DONE, VmJobs.FAILED) && !state.jobDismissed && j.message != null)
            ) {
                Box(Modifier.padding(start = 16.dp, end = 16.dp, top = 8.dp).testTag("job")) { JobBanner(state, actions) }
            }
            val content = Modifier.fillMaxWidth().weight(1f)
            when (tab) {
                HomeTab.PHONES -> PhonesTab(state, actions, content, preview, lastScreen, stats, onGetSystem = { tab = HomeTab.SYSTEMS })
                HomeTab.SYSTEMS -> SystemsTab(state, actions, content)
            }
        }
    }

    if (creating) {
        CreateDialog(state.roms, state.hostScreen, state.canRun32, onDismiss = { creating = false }) { romId, name, screen ->
            creating = false
            actions.create(romId, name, screen)
        }
    }
    if (about) AboutDialog(state.appVersion, actions, onDismiss = { about = false })
    if (choosingLanguage) {
        AppLanguageDialog(onDismiss = { choosingLanguage = false })
    }
    state.update?.let { UpdateDialog(it, state, actions, onShowSystems = { tab = HomeTab.SYSTEMS }) }
    if (state.job.state == VmJobs.NEEDS_CONFIRMATION && !state.jobDismissed) {
        AlertDialog(
            onDismissRequest = actions::dismissJob,
            icon = { Icon(Icons.Filled.Warning, contentDescription = null) },
            title = { Text(stringResource(R.string.home_unsigned_title)) },
            text = { Text(state.job.message ?: stringResource(R.string.home_unsigned_text)) },
            confirmButton = { TextButton(onClick = actions::confirmUnsigned) { Text(stringResource(R.string.home_import_anyway)) } },
            dismissButton = { TextButton(onClick = actions::dismissJob) { Text(stringResource(R.string.action_cancel)) } },
        )
    }
}

/** The top bar's menu: what is not about one phone or one system. */
@Composable
private fun AppMenu(state: HomeState, actions: HomeActions, onAbout: () -> Unit, onLanguage: () -> Unit) {
    var open by remember { mutableStateOf(false) }
    IconButton(onClick = { open = true }, modifier = Modifier.testTag("app-menu")) {
        Icon(Icons.Filled.MoreVert, contentDescription = stringResource(R.string.home_more))
    }
    DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
        DropdownMenuItem(
            text = { Text(stringResource(R.string.home_phone_check)) },
            leadingIcon = { Icon(Icons.Filled.CheckCircle, contentDescription = null) },
            onClick = { open = false; actions.openChecks() },
        )
        DropdownMenuItem(
            text = { Text(stringResource(R.string.home_language)) },
            leadingIcon = { Icon(Icons.Filled.Settings, contentDescription = null) },
            onClick = { open = false; onLanguage() },
        )
        DropdownMenuItem(
            text = { Text(stringResource(if (state.updateChecking) R.string.home_checking_updates else R.string.home_check_updates)) },
            leadingIcon = { Icon(Icons.Filled.Refresh, contentDescription = null) },
            enabled = !state.updateChecking,
            onClick = { open = false; actions.checkUpdates() },
        )
        DropdownMenuItem(
            text = { Text(stringResource(R.string.updates_on_open)) },
            trailingIcon = { Checkbox(checked = state.checksOnOpen, onCheckedChange = null) },
            modifier = Modifier.testTag("updates-on-open").semantics(mergeDescendants = true) {},
            onClick = { actions.setChecksOnOpen(!state.checksOnOpen) },
        )
        DropdownMenuItem(
            text = { Text(stringResource(R.string.home_licences)) },
            leadingIcon = { Icon(Icons.AutoMirrored.Filled.List, contentDescription = null) },
            onClick = { open = false; actions.openLicences() },
        )
        DropdownMenuItem(
            text = { Text(stringResource(R.string.home_about)) },
            leadingIcon = { Icon(Icons.Filled.Info, contentDescription = null) },
            onClick = { open = false; onAbout() },
        )
    }
}

/** What both tabs' lists show first: a phone-check problem, a newer app. */
private fun LazyListScope.banners(state: HomeState, actions: HomeActions) {
    state.checkProblem?.let { problem ->
        item(key = "check-problem") {
            Card(
                colors = CardDefaults.cardColors(
                    containerColor = MaterialTheme.colorScheme.errorContainer,
                    contentColor = MaterialTheme.colorScheme.onErrorContainer,
                ),
                modifier = Modifier.fillMaxWidth().testTag("check-problem"),
            ) {
                Row(
                    Modifier.padding(start = 16.dp, end = 8.dp, top = 8.dp, bottom = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Icon(Icons.Filled.Warning, contentDescription = null)
                    Text(problem, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
                    TextButton(onClick = actions::openChecks) { Text(stringResource(R.string.home_fix)) }
                }
            }
        }
    }
    state.appUpdateFound?.let { found ->
        item(key = "app-update") {
            Card(
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.secondaryContainer),
                modifier = Modifier.fillMaxWidth().testTag("app-update"),
            ) {
                Row(
                    Modifier.padding(start = 16.dp, end = 8.dp, top = 8.dp, bottom = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Icon(Icons.Filled.Refresh, contentDescription = null)
                    Text(
                        stringResource(R.string.updates_app_available, found.release.version),
                        style = MaterialTheme.typography.bodyMedium,
                        modifier = Modifier.weight(1f),
                    )
                    TextButton(onClick = actions::showUpdate) { Text(stringResource(R.string.updates_update)) }
                }
            }
        }
    }
}

/** The running job, or how the last one ended. */
@Composable
private fun JobBanner(state: HomeState, actions: HomeActions) {
    val j = state.job
    Card(
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.secondaryContainer),
        modifier = Modifier.fillMaxWidth(),
    ) {
        if (j.state == VmJobs.RUNNING) {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Row {
                    Text(
                        when (j.kind) {
                            VmJobs.IMPORT_ROM -> stringResource(R.string.jobs_importing_rom)
                            VmJobs.CREATE_CONTAINER -> stringResource(R.string.jobs_creating_virtual_phone)
                            VmJobs.DELETE_CONTAINER -> stringResource(R.string.jobs_deleting_virtual_phone)
                            else -> stringResource(R.string.jobs_deleting_rom)
                        },
                        style = MaterialTheme.typography.titleSmall,
                        modifier = Modifier.weight(1f),
                    )
                    if (j.total > 0) {
                        Text("${(100L * j.done / j.total).toInt()} %", style = MaterialTheme.typography.labelLarge)
                    }
                }
                if (j.total > 0) {
                    LinearProgressIndicator(progress = { j.done.toFloat() / j.total }, modifier = Modifier.fillMaxWidth())
                } else {
                    LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                }
            }
        } else {
            Row(Modifier.padding(start = 16.dp, end = 8.dp, top = 4.dp, bottom = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    j.message.orEmpty(),
                    color = if (j.state == VmJobs.FAILED) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSecondaryContainer,
                    style = MaterialTheme.typography.bodyMedium,
                    modifier = Modifier.weight(1f),
                )
                Spacer(Modifier.width(8.dp))
                TextButton(onClick = actions::dismissJob) { Text(stringResource(R.string.common_ok)) }
            }
        }
    }
}

private val listPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 96.dp)

@Composable
private fun PhonesTab(
    state: HomeState,
    actions: HomeActions,
    modifier: Modifier,
    preview: @Composable (String) -> Unit,
    lastScreen: @Composable (String) -> Unit,
    stats: @Composable (Library.Container, () -> Unit) -> Unit,
    onGetSystem: () -> Unit,
) {
    // The running ones (starting and stopping too) first, under their own heading.
    val running = state.running
    var statsFor by remember { mutableStateOf<String?>(null) }
    val list = rememberLazyListState()
    // A phone that starts moves up to the others that run: follow it there.
    var before by remember { mutableStateOf(running) }
    LaunchedEffect(running) {
        if ((running - before).isNotEmpty()) list.animateScrollToItem(0)
        before = running
    }
    LazyColumn(
        modifier.testTag("phones"),
        state = list,
        contentPadding = listPadding,
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        banners(state, actions)
        if (state.containers.isEmpty()) {
            item(key = "empty") { NoPhones(state.roms.isEmpty(), onGetSystem) }
        }
        val (on, off) = state.containers.partition { it.id in running }
        if (on.isNotEmpty()) {
            item(key = "running-title") { GroupTitle(stringResource(R.string.home_running_group)) }
            items(on, key = { it.id }) { c -> PhoneCard(c, state, actions, preview, lastScreen, onStats = { statsFor = c.id }) }
        }
        if (off.isNotEmpty() && on.isNotEmpty()) item(key = "stopped-title") { GroupTitle(stringResource(R.string.home_not_running)) }
        items(off, key = { it.id }) { c -> PhoneCard(c, state, actions, preview, lastScreen, onStats = {}) }
    }
    // Only while it runs; closed when it stops.
    LaunchedEffect(running) { if (statsFor !in running) statsFor = null }
    state.containers.firstOrNull { it.id == statsFor && it.id in running }?.let { c -> stats(c) { statsFor = null } }
}

@Composable
private fun GroupTitle(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.titleSmall,
        color = MaterialTheme.colorScheme.primary,
        modifier = Modifier.padding(top = 4.dp).testTag("group-$text"),
    )
}

@Composable
private fun NoPhones(noSystems: Boolean, onGetSystem: () -> Unit) {
    Column(
        Modifier.fillMaxWidth().padding(top = 48.dp, start = 16.dp, end = 16.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Image(painterResource(R.drawable.nestbox_logo), contentDescription = null, modifier = Modifier.size(112.dp))
        Text(stringResource(R.string.home_no_virtual_phones), style = MaterialTheme.typography.titleLarge)
        Text(
            stringResource(if (noSystems) R.string.home_no_phones_help else R.string.home_create_hint),
            style = MaterialTheme.typography.bodyMedium,
            textAlign = TextAlign.Center,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        if (noSystems) {
            Button(onClick = onGetSystem) {
                Icon(NbIcons.Download, contentDescription = null, modifier = Modifier.size(18.dp))
                Spacer(Modifier.width(8.dp))
                Text(stringResource(R.string.home_get_system))
            }
        }
    }
}

@Composable
private fun PhoneCard(
    c: Library.Container,
    state: HomeState,
    actions: HomeActions,
    preview: @Composable (String) -> Unit,
    lastScreen: @Composable (String) -> Unit,
    onStats: () -> Unit,
) {
    val s = state.statusOf(c.id)
    val busy = state.job.state == VmJobs.RUNNING
    // It runs (or starts, or stops).
    val mine = s.state != VmState.STOPPED
    val live = mine && s.state == VmState.RUNNING
    val cannotRun = c.needs32Bit && !state.canRun32
    var deleting by remember { mutableStateOf(false) }
    // A running phone's card stands out in the logo's teal.
    val colors = MaterialTheme.colorScheme
    val subtle = if (mine) colors.onPrimaryContainer.copy(alpha = 0.75f) else colors.onSurfaceVariant

    Card(
        colors = if (mine) {
            CardDefaults.cardColors(containerColor = colors.primaryContainer, contentColor = colors.onPrimaryContainer)
        } else {
            CardDefaults.cardColors(containerColor = colors.surfaceContainerLow)
        },
        border = if (mine) BorderStroke(1.dp, colors.primary.copy(alpha = 0.6f)) else null,
        modifier = Modifier.fillMaxWidth().testTag("container-${c.id}"),
    ) {
        Row(Modifier.padding(12.dp), horizontalArrangement = Arrangement.spacedBy(14.dp)) {
            // The screen: live while it runs, as last seen while stopped.
            Box(
                Modifier.size(width = 104.dp, height = 184.dp),
                contentAlignment = Alignment.Center,
            ) {
                when {
                    live -> preview(c.id)
                    !mine && c.id in state.lastScreens -> lastScreen(c.id)
                    else -> ScreenPlaceholder(c.androidApi, mine)
                }
            }
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(verticalAlignment = Alignment.Top) {
                    Text(
                        c.name,
                        style = MaterialTheme.typography.titleMedium,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f).padding(top = 10.dp),
                    )
                    PhoneMenu(c, mine, live, busy, actions, onDelete = { deleting = true })
                }
                StatusLabel(if (mine) s.state else VmState.STOPPED)
                val rom = state.roms.firstOrNull { it.id == c.romId }?.name ?: c.romId
                Text(
                    listOfNotNull(rom, "${c.screen.width} × ${c.screen.height}", state.sizes[c.id]?.let { formatBytes(it) })
                        .joinToString(" · "),
                    style = MaterialTheme.typography.bodySmall,
                    color = subtle,
                    modifier = Modifier.testTag("container-${c.id}-details"),
                )
                // Why its last start failed.
                s.error?.takeIf { !mine }?.let {
                    Text(
                        it,
                        color = MaterialTheme.colorScheme.error,
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.testTag("container-${c.id}-error"),
                    )
                }
                if (cannotRun) {
                    Text(
                        stringResource(R.string.home_cannot_start_32),
                        color = MaterialTheme.colorScheme.error,
                        style = MaterialTheme.typography.bodySmall,
                    )
                } else if (c.needs32Bit && (state.translates32 || (state.canTranslate32 && c.settings.translate32))) {
                    Text(
                        stringResource(R.string.home_translated_32),
                        style = MaterialTheme.typography.bodySmall,
                        color = subtle,
                        modifier = Modifier.testTag("container-${c.id}-translated"),
                    )
                }
                Spacer(Modifier.weight(1f))
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (mine) {
                        Button(onClick = { actions.open(c.id) }, enabled = live) { Text(stringResource(R.string.action_open)) }
                        OutlinedButton(onClick = { actions.stop(c.id) }, enabled = s.state != VmState.STOPPING) {
                            Icon(NbIcons.Stop, contentDescription = null, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(6.dp))
                            Text(stringResource(R.string.action_stop))
                        }
                        if (live) {
                            FilledTonalIconButton(onClick = onStats, modifier = Modifier.testTag("stats-${c.id}")) {
                                Icon(NbIcons.Stats, contentDescription = stringResource(R.string.home_stats))
                            }
                        }
                    } else {
                        Button(
                            onClick = { actions.start(c.id) },
                            enabled = !busy && !cannotRun,
                            contentPadding = ButtonDefaults.ButtonWithIconContentPadding,
                        ) {
                            Icon(Icons.Filled.PlayArrow, contentDescription = null, modifier = Modifier.size(18.dp))
                            Spacer(Modifier.width(6.dp))
                            Text(stringResource(R.string.action_start))
                        }
                    }
                }
                if (mine) state.installStatus?.takeIf { it.first == c.id }?.let { Text(it.second, style = MaterialTheme.typography.bodySmall) }
            }
        }
    }

    if (deleting) {
        AlertDialog(
            onDismissRequest = { deleting = false },
            icon = { Icon(Icons.Filled.Delete, contentDescription = null) },
            title = { Text(stringResource(R.string.home_delete_container_title, c.name)) },
            text = { Text(stringResource(R.string.home_delete_container_text)) },
            confirmButton = {
                TextButton(onClick = { deleting = false; actions.delete(c.id) }, modifier = Modifier.testTag("confirm-delete")) {
                    Text(stringResource(R.string.action_delete))
                }
            },
            dismissButton = { TextButton(onClick = { deleting = false }) { Text(stringResource(R.string.action_cancel)) } },
        )
    }
}

/** A phone's ⋮ menu: what is used less often than start, open and stop. */
@Composable
private fun PhoneMenu(c: Library.Container, mine: Boolean, live: Boolean, busy: Boolean, actions: HomeActions, onDelete: () -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        IconButton(onClick = { open = true }, modifier = Modifier.testTag("menu-${c.id}")) {
            Icon(Icons.Filled.MoreVert, contentDescription = stringResource(R.string.home_more_for, c.name))
        }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            if (live) {
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.home_install_app)) },
                    leadingIcon = { Icon(NbIcons.Download, contentDescription = null) },
                    onClick = { open = false; actions.installApp(c.id) },
                )
            }
            DropdownMenuItem(
                text = { Text(stringResource(R.string.action_settings)) },
                leadingIcon = { Icon(Icons.Filled.Settings, contentDescription = null) },
                onClick = { open = false; actions.openSettings(c.id) },
            )
            if (!mine) {
                DropdownMenuItem(
                    text = { Text(stringResource(R.string.action_delete)) },
                    leadingIcon = { Icon(Icons.Filled.Delete, contentDescription = null) },
                    enabled = !busy,
                    onClick = { open = false; onDelete() },
                )
            }
        }
    }
}

/** Where a phone's screen goes before it has been seen: its Android version on a dark screen. */
@Composable
private fun ScreenPlaceholder(api: Int, starting: Boolean) {
    Box(
        Modifier
            .size(width = 84.dp, height = 168.dp)
            .clip(RoundedCornerShape(12.dp))
            .background(Color(0xFF1A2120)),
        contentAlignment = Alignment.Center,
    ) {
        if (starting) {
            LinearProgressIndicator(Modifier.width(48.dp))
        } else {
            AndroidBadge(api, size = 32.dp, darkBackground = true)
        }
    }
}

/** Stopped, starting, running, stopping: a dot and the word. */
@Composable
private fun StatusLabel(state: Int) {
    val (text, dot) = when (state) {
        VmState.RUNNING -> stringResource(R.string.home_status_running) to StatusColors.ok()
        VmState.STARTING -> stringResource(R.string.home_status_starting) to StatusColors.warn()
        VmState.STOPPING -> stringResource(R.string.home_status_stopping) to StatusColors.warn()
        else -> stringResource(R.string.home_status_stopped) to MaterialTheme.colorScheme.outline
    }
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        Box(Modifier.size(8.dp).clip(CircleShape).background(dot))
        Text(text, style = MaterialTheme.typography.labelLarge)
    }
}

@Composable
private fun SystemsTab(state: HomeState, actions: HomeActions, modifier: Modifier) {
    val busy = state.job.state == VmJobs.RUNNING
    var deletingRom by remember { mutableStateOf<Library.Rom?>(null) }
    var askingUrl by remember { mutableStateOf(false) }
    val updates = state.romUpdates
    // Which catalog entry the running import is, to show it there.
    var downloading by remember { mutableStateOf<String?>(null) }
    val downloadingNow = downloading.takeIf { busy && state.job.kind == VmJobs.IMPORT_ROM }

    LazyColumn(modifier.testTag("systems"), contentPadding = listPadding, verticalArrangement = Arrangement.spacedBy(8.dp)) {
        banners(state, actions)
        item(key = "installed-title") { InstalledTitle(state, updates, actions) }
        if (state.roms.isEmpty()) {
            item(key = "installed-none") {
                Text(
                    stringResource(R.string.home_no_system),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        items(state.roms.sortedWith(compareBy({ it.androidApi }, { it.name })), key = { "rom-" + it.id }) { r ->
            val entry = RomCatalog.entries.firstOrNull { it.id == r.id }
            InstalledRom(
                r,
                state,
                busy,
                update = updates[r.id].takeIf { entry != null },
                updating = downloadingNow == r.id,
                onUpdate = {
                    if (entry != null) {
                        downloading = entry.id
                        actions.importUrl(entry.url)
                    }
                },
                onDelete = { deletingRom = r },
            )
        }

        item(key = "catalog-title") {
            Column(Modifier.padding(top = 16.dp)) {
                SectionTitle(stringResource(R.string.home_download_section))
                Text(
                    stringResource(R.string.home_systems_intro),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        items(RomCatalog.entries, key = { "cat-" + it.id }) { e ->
            CatalogRow(
                e,
                installed = state.roms.any { it.id == e.id },
                running = downloadingNow == e.id,
                enabled = !busy,
                translated = e.only32Bit && !state.host32Bit,
                cannotRun = e.only32Bit && !state.canRun32,
            ) {
                downloading = e.id
                actions.importUrl(e.url)
            }
        }

        item(key = "other-title") {
            Column(Modifier.padding(top = 16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                SectionTitle(stringResource(R.string.home_other_roms))
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedButton(onClick = actions::importFile, enabled = !busy) {
                        Icon(NbIcons.FolderOpen, contentDescription = null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(8.dp))
                        Text(stringResource(R.string.home_import_rom))
                    }
                    OutlinedButton(onClick = { askingUrl = true }, enabled = !busy) {
                        Icon(NbIcons.Link, contentDescription = null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(8.dp))
                        Text(stringResource(R.string.home_download_rom))
                    }
                }
            }
        }
    }

    deletingRom?.let { r ->
        AlertDialog(
            onDismissRequest = { deletingRom = null },
            icon = { Icon(Icons.Filled.Delete, contentDescription = null) },
            title = { Text(stringResource(R.string.home_delete_rom_title, r.name)) },
            text = { Text(stringResource(R.string.home_delete_rom_text)) },
            confirmButton = {
                TextButton(onClick = { deletingRom = null; actions.deleteRom(r.id) }, modifier = Modifier.testTag("confirm-delete")) {
                    Text(stringResource(R.string.action_delete))
                }
            },
            dismissButton = { TextButton(onClick = { deletingRom = null }) { Text(stringResource(R.string.action_cancel)) } },
        )
    }
    if (askingUrl) {
        // The latest release's ROM (card R8); any other https address works.
        var url by remember { mutableStateOf(Updates.ROM_URL) }
        AlertDialog(
            onDismissRequest = { askingUrl = false },
            title = { Text(stringResource(R.string.home_download_rom_title)) },
            text = {
                OutlinedTextField(
                    value = url,
                    onValueChange = { url = it.trim() },
                    label = { Text(stringResource(R.string.home_package_address)) },
                    singleLine = true,
                    modifier = Modifier.testTag("rom-url"),
                )
            },
            confirmButton = {
                TextButton(
                    enabled = url.startsWith("https://") && url.length > 8,
                    onClick = { askingUrl = false; actions.importUrl(url) },
                    modifier = Modifier.testTag("rom-url-download"),
                ) { Text(stringResource(R.string.home_download)) }
            },
            dismissButton = { TextButton(onClick = { askingUrl = false }) { Text(stringResource(R.string.action_cancel)) } },
        )
    }
}

@Composable
private fun SectionTitle(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.titleSmall,
        color = MaterialTheme.colorScheme.primary,
        modifier = Modifier.padding(top = 4.dp, bottom = 4.dp),
    )
}

/** The installed systems' title, with the check for later builds of them. */
@Composable
private fun InstalledTitle(state: HomeState, updates: Map<String, String>, actions: HomeActions) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            SectionTitle(stringResource(R.string.home_installed_section))
            if (state.roms.isNotEmpty() && state.romCheck.time > 0) {
                val day = remember(state.romCheck.time) {
                    DateFormat.getDateInstance(DateFormat.MEDIUM).format(Date(state.romCheck.time))
                }
                Text(
                    when (updates.size) {
                        0 -> stringResource(R.string.updates_roms_none_found, day)
                        1 -> stringResource(R.string.updates_roms_one_available)
                        else -> stringResource(R.string.updates_roms_available, updates.size)
                    },
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.testTag("rom-check"),
                )
            }
        }
        if (state.roms.isNotEmpty()) {
            TextButton(onClick = actions::checkUpdates, enabled = !state.updateChecking, modifier = Modifier.testTag("check-roms")) {
                Text(stringResource(if (state.updateChecking) R.string.updates_checking else R.string.updates_check))
            }
        }
    }
}

@Composable
private fun InstalledRom(
    r: Library.Rom,
    state: HomeState,
    busy: Boolean,
    /** A later build in the latest release. */
    update: String?,
    /** Which is being downloaded. */
    updating: Boolean,
    onUpdate: () -> Unit,
    onDelete: () -> Unit,
) {
    Card(
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow),
        modifier = Modifier.fillMaxWidth().testTag("rom-${r.id}"),
    ) {
        Row(
            Modifier.padding(start = 12.dp, top = 12.dp, bottom = 12.dp, end = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            AndroidBadge(r.androidApi)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(r.name, style = MaterialTheme.typography.titleSmall)
                Text(
                    listOfNotNull(
                        Library.androidVersion(r.androidApi)?.let { stringResource(R.string.home_android_version, it) },
                        stringResource(R.string.home_api, r.androidApi),
                        if (r.verified) stringResource(R.string.home_verified) else stringResource(R.string.home_unverified),
                        formatBytes(r.bytes),
                    ).joinToString(" · "),
                    style = MaterialTheme.typography.bodySmall,
                    color = if (r.verified) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.error,
                )
                r.buildVersion?.let {
                    Text(stringResource(R.string.home_build, it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                if (update != null) {
                    Text(
                        stringResource(R.string.updates_rom_new_build, update),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.primary,
                    )
                    if (updating) {
                        Text(stringResource(R.string.updates_updating), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary)
                    } else {
                        FilledTonalButton(onClick = onUpdate, enabled = !busy, modifier = Modifier.testTag("update-rom-${r.id}")) {
                            Text(stringResource(R.string.updates_update))
                        }
                    }
                }
                if (r.needs32Bit && !state.host32Bit) {
                    Text(
                        stringResource(if (state.canRun32) R.string.rom_translated_32bit else R.string.rom_no_32bit),
                        style = MaterialTheme.typography.bodySmall,
                        color = if (state.canRun32) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.error,
                        modifier = Modifier.testTag("rom-${r.id}-32bit"),
                    )
                }
            }
            IconButton(onClick = onDelete, enabled = !busy, modifier = Modifier.testTag("delete-rom-${r.id}")) {
                Icon(
                    Icons.Filled.Delete,
                    contentDescription = stringResource(R.string.rom_delete_description, r.name),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
private fun CatalogRow(
    e: RomCatalog.Entry,
    installed: Boolean,
    running: Boolean,
    enabled: Boolean,
    /** Its 32-bit code would run translated here. */
    translated: Boolean,
    cannotRun: Boolean,
    onDownload: () -> Unit,
) {
    Row(
        Modifier.fillMaxWidth().padding(vertical = 4.dp).testTag("catalog-${e.id}"),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        AndroidBadge(e.androidApi)
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(e.title, style = MaterialTheme.typography.bodyLarge)
                if (e.recommended) {
                    Surface(shape = RoundedCornerShape(6.dp), color = MaterialTheme.colorScheme.primaryContainer) {
                        Text(
                            stringResource(R.string.home_start_here),
                            style = MaterialTheme.typography.labelSmall,
                            modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                        )
                    }
                }
            }
            Text(
                listOfNotNull(
                    "${e.year}",
                    stringResource(R.string.home_about_size, e.sizeMb),
                    if (e.only32Bit) "32-bit" else null,
                    if (e.only64Bit) stringResource(R.string.home_only_64) else null,
                ).joinToString(" · "),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (cannotRun) {
                Text(stringResource(R.string.rom_no_32bit), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
            } else if (translated) {
                Text(stringResource(R.string.rom_translated_32bit), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        when {
            running -> Text(stringResource(R.string.home_downloading), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary)
            installed -> Text(stringResource(R.string.home_installed), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
            else -> FilledTonalButton(onClick = onDownload, enabled = enabled && !cannotRun) { Text(stringResource(R.string.home_get)) }
        }
    }
    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
}

/** What the update check found, with the next step it offers. */
@Composable
private fun UpdateDialog(r: Updates.Result, state: HomeState, actions: HomeActions, onShowSystems: () -> Unit) {
    val updates = state.romUpdates
    val app = state.appUpdate
    val updating = app is AppUpdate.State.Downloading || app is AppUpdate.State.Installing
    val jobRuns = state.job.state == VmJobs.RUNNING
    fun names(ids: Set<String>) = state.roms.filter { it.id in ids }.sortedBy { it.androidApi }.joinToString("\n") { "• " + it.name }
    AlertDialog(
        onDismissRequest = { if (!updating) actions.dismissUpdate() },
        icon = { Icon(Icons.Filled.Refresh, contentDescription = null) },
        title = { Text(stringResource(R.string.updates_title)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.testTag("update-result")) {
                when (r) {
                    is Updates.Result.Found -> {
                        Text(
                            stringResource(
                                if (r.appUpdate) R.string.updates_app_available else R.string.updates_up_to_date,
                                r.release.version,
                            ),
                        )
                        if (r.appUpdate) AppUpdateNote(r.release, state, jobRuns, actions)
                        if (updates.isNotEmpty()) {
                            Text(stringResource(R.string.updates_roms_newer, names(updates.keys)))
                        } else if (r.romBuilds.isNotEmpty() && r.unknownRoms.isEmpty()) {
                            Text(stringResource(R.string.updates_roms_latest))
                        }
                        if (r.unknownRoms.isNotEmpty()) Text(stringResource(R.string.updates_unknown_roms, names(r.unknownRoms)))
                    }
                    Updates.Result.NoRelease -> Text(stringResource(R.string.updates_none))
                    is Updates.Result.Failed -> Text(
                        stringResource(
                            R.string.updates_failed,
                            reasonText(r.reason),
                        ),
                    )
                }
                Text(
                    stringResource(R.string.updates_source_note, Updates.REPO),
                    style = MaterialTheme.typography.bodySmall,
                )
            }
        },
        confirmButton = {
            Row {
                if (updating) {
                    TextButton(onClick = actions::cancelAppUpdate) { Text(stringResource(R.string.action_cancel)) }
                }
                if (updating) return@Row
                val apk = (r as? Updates.Result.Found)?.takeIf { it.appUpdate }?.release?.apk
                if (apk != null) {
                    TextButton(onClick = { actions.updateApp(apk) }, enabled = !jobRuns, modifier = Modifier.testTag("update-app")) {
                        Text(stringResource(R.string.updates_update))
                    }
                }
                if (r is Updates.Result.Found && updates.isNotEmpty()) {
                    TextButton(onClick = { actions.dismissUpdate(); onShowSystems() }) { Text(stringResource(R.string.updates_show_systems)) }
                }
                TextButton(onClick = actions::dismissUpdate) { Text(stringResource(R.string.action_close)) }
            }
        },
    )
}

@Composable
private fun reasonText(reason: Updates.Reason): String = when (reason) {
    is Updates.Reason.Text -> reason.text
    is Updates.Reason.Resource -> stringResource(reason.id, *reason.args.toTypedArray())
}

/** How the app's own update goes, or what it will do. */
@Composable
private fun AppUpdateNote(release: Updates.Release, state: HomeState, jobRuns: Boolean, actions: HomeActions) {
    when (val s = state.appUpdate) {
        is AppUpdate.State.Downloading -> {
            Text(stringResource(R.string.app_update_downloading, formatBytes(s.done), formatBytes(s.total)))
            LinearProgressIndicator(progress = { s.done.toFloat() / s.total }, modifier = Modifier.fillMaxWidth())
        }
        AppUpdate.State.Installing -> {
            Text(stringResource(R.string.app_update_installing))
            LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
        }
        AppUpdate.State.Idle, is AppUpdate.State.Failed -> {
            if (s is AppUpdate.State.Failed) {
                Text(stringResource(R.string.app_update_failed, reasonText(s.reason)), color = MaterialTheme.colorScheme.error)
            } else if (release.apk != null) {
                Text(
                    stringResource(
                        when {
                            jobRuns -> R.string.app_update_wait_job
                            state.running.isNotEmpty() -> R.string.app_update_stops_phones
                            else -> R.string.app_update_android_asks
                        },
                    ),
                )
            }
            TextButton(onClick = { actions.openPage(release.page) }) { Text(stringResource(R.string.updates_release_page)) }
        }
    }
}

@Composable
private fun AboutDialog(version: String, actions: HomeActions, onDismiss: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        icon = { Image(painterResource(R.drawable.nestbox_logo), contentDescription = null, modifier = Modifier.size(64.dp)) },
        title = { Text(stringResource(R.string.app_name) + if (version.isNotEmpty()) " $version" else "") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.testTag("about")) {
                Text(stringResource(R.string.home_about_tagline))
                Text(
                    stringResource(R.string.home_about_license),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_close)) } },
        dismissButton = {
            TextButton(onClick = { onDismiss(); actions.openPage(PROJECT_PAGE) }) { Text(stringResource(R.string.home_project_page)) }
        },
    )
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
        Text(stringResource(R.string.home_screen_title), style = MaterialTheme.typography.labelLarge)
        val options = (listOfNotNull(host) + Library.Screen.PRESETS + selected).distinct()
        for (o in options) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier.fillMaxWidth()
                    .selectable(selected = o == selected, onClick = { onSelect(o) })
                    .testTag("screen-${o.arg}"),
            ) {
                RadioButton(selected = o == selected, onClick = { onSelect(o) })
                Text(if (o == host) stringResource(R.string.home_recommended_screen, o.label) else o.label)
            }
        }
        Text(
            stringResource(R.string.home_screen_larger_note),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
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
    val sorted = remember(roms) { roms.sortedWith(compareBy({ it.androidApi }, { it.name })) }
    // The recommended system if it is installed, else the first this phone can run.
    var romId by remember {
        val runnable = sorted.filter { canRun32 || !it.needs32Bit }
        mutableStateOf((runnable.firstOrNull { it.id == Updates.ROM_ID } ?: runnable.firstOrNull() ?: sorted.firstOrNull())?.id)
    }
    // The phone's own screen when the guest can have it.
    var screen by remember { mutableStateOf(host ?: Library.Screen.DEFAULT) }
    AlertDialog(
        onDismissRequest = onDismiss,
        icon = { Icon(NbIcons.Smartphone, contentDescription = null) },
        title = { Text(stringResource(R.string.create_title)) },
        text = {
            Column(
                verticalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.verticalScroll(rememberScrollState()),
            ) {
                OutlinedTextField(
                    value = name,
                    onValueChange = { name = it.take(40) },
                    label = { Text(stringResource(R.string.create_name)) },
                    placeholder = { Text(stringResource(R.string.create_placeholder)) },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth().testTag("new-name"),
                )
                Text(stringResource(R.string.create_system), style = MaterialTheme.typography.labelLarge, modifier = Modifier.padding(top = 4.dp))
                for (r in sorted) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.fillMaxWidth().selectable(selected = romId == r.id, onClick = { romId = r.id }),
                    ) {
                        RadioButton(selected = romId == r.id, onClick = { romId = r.id })
                        Text(
                            r.name + (if (r.verified) "" else stringResource(R.string.home_unverified_suffix)) +
                                if (r.needs32Bit && !canRun32) stringResource(R.string.home_needs32_suffix) else "",
                            modifier = Modifier.weight(1f),
                        )
                        Text(
                            Library.androidVersion(r.androidApi) ?: "",
                            style = MaterialTheme.typography.labelLarge,
                            fontWeight = FontWeight.Bold,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
                Spacer(Modifier.height(4.dp))
                ScreenChoice(screen, host) { screen = it }
            }
        },
        confirmButton = {
            TextButton(enabled = romId != null, onClick = { onCreate(romId!!, name.trim(), screen) }) { Text(stringResource(R.string.create_create)) }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_cancel)) } },
    )
}

/** The app language: Follow system, Simplified Chinese or English. */
@Composable
private fun AppLanguageDialog(onDismiss: () -> Unit) {
    val context = LocalContext.current
    val current = AppLanguageStore.get(context)
    fun choose(language: AppLanguage) {
        onDismiss()
        if (language != current) {
            AppLanguageStore.set(context, language)
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) (context as? Activity)?.recreate()
        }
    }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.app_language_title)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(stringResource(R.string.app_language_summary), style = MaterialTheme.typography.bodySmall)
                AppLanguage.entries.forEach { language ->
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.fillMaxWidth().selectable(
                            selected = language == current,
                            onClick = { choose(language) },
                        ).testTag("app-language-${language.name}"),
                    ) {
                        RadioButton(
                            selected = language == current,
                            onClick = { choose(language) },
                        )
                        Text(
                            stringResource(
                                when (language) {
                                    AppLanguage.System -> R.string.app_language_system
                                    AppLanguage.Chinese -> R.string.app_language_chinese
                                    AppLanguage.English -> R.string.app_language_english
                                },
                            ),
                        )
                    }
                }
                Text(stringResource(R.string.app_language_note), style = MaterialTheme.typography.bodySmall)
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.common_ok)) } },
    )
}
