package org.nestbox.app

import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.Environment
import android.os.SystemClock
import android.widget.Toast
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.addPathNodes
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import java.util.Locale

/**
 * The floating card over a running virtual phone: one panel with the
 * System, Apps and Tools tabs. It replaces the former single-list slide-in
 * menu, so there is only ever one panel at the left edge.
 *
 * The System tab shows the guest's facts and quick controls (Console, Back,
 * Home, Recents, Stop, Volume, Power). The Apps tab lists the apps already
 * on this phone and installs one, base APK and all splits, into the running
 * guest. The Tools tab keeps the old menu's actions: install an APK file,
 * capture the screen, stats, the FPS display (off by default), settings,
 * clipboard sync and guest diagnostics. All text is in resources
 * (values/strings.xml, values-zh/strings.xml).
 */
private enum class PanelTab { System, Apps, Tools }

private val HP_BG = Color(0xF2151922)
private val HP_LINE = Color(0xFF2A3340)
private val HP_ACCENT = Color(0xFF7FD6C2)
private val HP_TEXT = Color(0xFFE8EDF2)
private val HP_DIM = Color(0xFF93A0AD)
private val HP_CHIP = Color(0xFF232D3A)

private fun panelIcon(name: String, path: String): ImageVector =
    ImageVector.Builder(name, 24.dp, 24.dp, 24f, 24f)
        .addPath(addPathNodes(path), fill = SolidColor(Color.Black)).build()

private val PanelCopyIcon = panelIcon(
    "Copy",
    "M16,1H4C2.9,1 2,1.9 2,3v14h2V3h12V1zM19,5H8C6.9,5 6,5.9 6,7v14c0,1.1 0.9,2 2,2h11c1.1,0 2,-0.9 2,-2V7c0,-1.1 -0.9,-2 -2,-2zM19,21H8V7h11v14z",
)
private val PanelBugIcon = panelIcon(
    "Bug",
    "M20,8h-2.81c-0.45,-0.78 -1.07,-1.45 -1.82,-1.96L17,4.41 15.59,3l-2.17,2.17C12.96,5.06 12.49,5 12,5s-0.96,0.06 -1.42,0.17L8.41,3 7,4.41l1.62,1.63C7.88,6.55 7.26,7.22 6.81,8H4v2h2.09c-0.05,0.33 -0.09,0.66 -0.09,1v1H4v2h2v1c0,0.34 0.04,0.67 0.09,1H4v2h2.81c1.04,1.79 2.97,3 5.19,3s4.15,-1.21 5.19,-3H20v-2h-2.09c0.05,-0.33 0.09,-0.66 0.09,-1v-1h2v-2h-2v-1c0,-0.34 -0.04,-0.67 -0.09,-1H20V8zM14,14h-4v-2h4v2zM14,18h-4v-2h4v2z",
)

@Composable
fun InPhonePanel(state: DisplayMenuState, actions: DisplayMenuActions, close: () -> Unit, askStop: () -> Unit) {
    var tab by remember { mutableStateOf(PanelTab.System) }
    Box(
        Modifier
            .width(340.dp)
            .clip(RoundedCornerShape(24.dp))
            .background(HP_BG)
            .border(1.dp, HP_LINE, RoundedCornerShape(24.dp))
            .padding(14.dp),
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.size(8.dp).clip(RoundedCornerShape(4.dp)).background(HP_ACCENT))
                Spacer(Modifier.width(8.dp))
                Text(
                    state.name.ifEmpty { stringResource(R.string.menu_virtual_phone) },
                    color = HP_TEXT, fontSize = 15.sp, fontWeight = FontWeight.SemiBold,
                    maxLines = 1, overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                val closeLabel = stringResource(R.string.panel_close)
                Text(
                    "×", color = HP_DIM, fontSize = 20.sp,
                    modifier = Modifier.clickable { close() }
                        .semantics { contentDescription = closeLabel }
                        .testTag("panel-close")
                        .padding(horizontal = 6.dp),
                )
            }
            Row(
                Modifier.fillMaxWidth().clip(RoundedCornerShape(50)).background(Color(0xFF1B2230)).padding(3.dp),
            ) {
                PanelTab.entries.forEach { t ->
                    val label = when (t) {
                        PanelTab.System -> stringResource(R.string.panel_tab_system)
                        PanelTab.Apps -> stringResource(R.string.panel_tab_apps)
                        PanelTab.Tools -> stringResource(R.string.panel_tab_tools)
                    }
                    Box(
                        Modifier.weight(1f).clip(RoundedCornerShape(50))
                            .background(if (tab == t) Color(0xFF2C3644) else Color.Transparent)
                            .clickable { tab = t }
                            .testTag("panel-tab-" + t.name.lowercase())
                            .padding(vertical = 7.dp),
                        contentAlignment = Alignment.Center,
                    ) { Text(label, color = if (tab == t) HP_TEXT else HP_DIM, fontSize = 12.sp) }
                }
            }
            when (tab) {
                PanelTab.System -> SystemTab(state, actions, close, askStop)
                PanelTab.Apps -> AppsTab(state)
                PanelTab.Tools -> ToolsTab(state, actions, close)
            }
        }
    }
}

@Composable
private fun InfoRow(k: String, v: String) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(k, color = HP_DIM, fontSize = 12.sp, modifier = Modifier.weight(1f))
        Text(v, color = HP_TEXT, fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
private fun SystemTab(state: DisplayMenuState, actions: DisplayMenuActions, close: () -> Unit, askStop: () -> Unit) {
    val scr = state.screen
    val ctx = LocalContext.current
    var memGb by remember { mutableStateOf(-1.0) }
    var tempC by remember { mutableStateOf(-1) }
    LaunchedEffect(state.containerId) {
        while (true) {
            runCatching {
                val s = VmStats.sample(ctx, VmClient.slotOf(state.containerId) ?: 0)
                memGb = s.guestMemKb / 1024.0 / 1024.0
            }
            runCatching {
                val f = File("/sys/class/thermal/thermal_zone0/temp")
                if (f.exists()) tempC = f.readText().trim().toInt() / 1000
            }
            kotlinx.coroutines.delay(1000)
        }
    }
    val am = ctx.getSystemService(Context.ACTIVITY_SERVICE) as android.app.ActivityManager
    val mi = android.app.ActivityManager.MemoryInfo().also { am.getMemoryInfo(it) }
    val dash = stringResource(R.string.panel_value_dash)
    val android = state.androidApi.takeIf { it > 0 }?.let {
        Library.androidVersion(it)?.let { v -> stringResource(R.string.menu_android_version, v) } ?: "Android API $it"
    }
    val phone = buildString {
        append("${Build.MANUFACTURER} ${Build.MODEL}")
        if (Build.VERSION.SDK_INT >= 31) Build.SOC_MODEL?.takeIf { it.isNotEmpty() }?.let { append(" · $it") }
    }
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        InfoRow(
            stringResource(R.string.panel_row_system),
            listOfNotNull(android, state.name.ifEmpty { null }).joinToString(" · ").ifEmpty { dash },
        )
        InfoRow(
            stringResource(R.string.panel_row_display),
            if (scr != null) stringResource(R.string.panel_display_value, scr.width, scr.height, scr.dpi) else dash,
        )
        InfoRow(
            stringResource(R.string.panel_row_rendering),
            when {
                state.gpu -> stringResource(R.string.panel_render_gpu)
                state.rendered -> stringResource(R.string.panel_render_swiftshader)
                else -> stringResource(R.string.panel_render_guest_software)
            },
        )
        InfoRow(
            stringResource(R.string.panel_row_cpu_memory),
            stringResource(
                R.string.panel_cpu_memory_value,
                Runtime.getRuntime().availableProcessors(),
                mi.totalMem / 1024 / 1024 / 1024,
            ),
        )
        InfoRow(stringResource(R.string.panel_row_live_fps), if (state.fps >= 0) "${state.fps}" else dash)
        InfoRow(
            stringResource(R.string.panel_row_guest_memory),
            if (memGb >= 0) stringResource(R.string.panel_value_gb, String.format(Locale.US, "%.2f", memGb)) else dash,
        )
        InfoRow(stringResource(R.string.panel_row_phone_temp), if (tempC >= 0) stringResource(R.string.panel_value_temp, tempC) else dash)
        InfoRow(stringResource(R.string.panel_row_phone), phone)
        InfoRow(
            stringResource(R.string.panel_row_engine),
            if (state.appVersion.isNotEmpty()) "Nestbox ${state.appVersion}" else "Nestbox",
        )
        Spacer(Modifier.size(2.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            ActionChip(stringResource(R.string.panel_console), tag = "panel-console") { close(); actions.backToNestbox() }
            ActionChip(stringResource(R.string.panel_back), tag = "panel-back") { close(); actions.guestKey(GuestKeys.BACK) }
            ActionChip(stringResource(R.string.panel_home), tag = "panel-home") { close(); actions.guestKey(GuestKeys.HOME) }
            if (state.hasRecentsKey) {
                ActionChip(stringResource(R.string.panel_recents), tag = "panel-recents") { close(); actions.guestKey(GuestKeys.APP_SWITCH) }
            }
            ActionChip(stringResource(R.string.panel_stop), fg = Color(0xFFFF8A80), tag = "panel-stop") { askStop() }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            ActionChip(stringResource(R.string.panel_volume_up), Modifier.weight(1f), tag = "panel-volume-up") { actions.guestKey(115) }
            ActionChip(stringResource(R.string.panel_volume_down), Modifier.weight(1f), tag = "panel-volume-down") { actions.guestKey(114) }
            ActionChip(stringResource(R.string.panel_power), Modifier.weight(1f), tag = "panel-power") { actions.guestKey(116) }
        }
    }
}

@Composable
private fun RowScope.ActionChip(
    label: String,
    modifier: Modifier = Modifier.weight(1f),
    fg: Color = HP_TEXT,
    tag: String? = null,
    onClick: () -> Unit,
) {
    Box(
        modifier.clip(RoundedCornerShape(10.dp)).background(HP_CHIP).clickable(onClick = onClick)
            .then(if (tag != null) Modifier.testTag(tag) else Modifier)
            .padding(vertical = 8.dp),
        contentAlignment = Alignment.Center,
    ) { Text(label, color = fg, fontSize = 12.sp, maxLines = 1) }
}

data class HostAppItem(
    val pkg: String,
    val name: String,
    val sizeBytes: Long,
    val icon: androidx.compose.ui.graphics.ImageBitmap?,
)

/** The phone's launcher apps, read on the IO thread; kept so the Apps tab opens at once. */
object PanelAppsCache {
    var apps: List<HostAppItem>? = null
    var icons: Map<String, androidx.compose.ui.graphics.ImageBitmap> = emptyMap()

    /** Reads the list early (DisplayActivity.onCreate) so the first Apps tab opens at once. */
    fun warm(ctx: Context) {
        if (apps != null) return
        try {
            val pm = ctx.packageManager
            val i = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
            apps = pm.queryIntentActivities(i, 0).mapNotNull { it.activityInfo?.applicationInfo }
                .distinctBy { it.packageName }
                .filter { it.packageName != ctx.packageName }
                .map { ai -> HostAppItem(ai.packageName, pm.getApplicationLabel(ai).toString(), File(ai.sourceDir).length(), null) }
                .sortedBy { it.name.lowercase() }
        } catch (_: Throwable) {
        }
    }
}

@Composable
private fun AppsTab(state: DisplayMenuState) {
    val ctx = LocalContext.current
    var apps by remember { mutableStateOf(PanelAppsCache.apps) }
    var icons by remember { mutableStateOf(PanelAppsCache.icons) }
    var query by remember { mutableStateOf("") }
    var installing by remember { mutableStateOf<String?>(null) }
    var installed by remember { mutableStateOf(setOf<String>()) }
    var failure by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    LaunchedEffect(Unit) {
        // Names and sizes first: the cached list is on screen at once, then a fresh
        // query (the phone may have installed an app since) replaces it.
        val l = withContext(Dispatchers.IO) {
            val pm = ctx.packageManager
            val i = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
            pm.queryIntentActivities(i, 0).mapNotNull { it.activityInfo?.applicationInfo }
                .distinctBy { it.packageName }
                .filter { it.packageName != ctx.packageName }
                .map { ai -> HostAppItem(ai.packageName, pm.getApplicationLabel(ai).toString(), File(ai.sourceDir).length(), null) }
                .sortedBy { it.name.lowercase() }
        }
        if (l != PanelAppsCache.apps) {
            PanelAppsCache.apps = l
            apps = l
        }
        // Any app without a cached icon -> load the missing ones.
        if (PanelAppsCache.apps.orEmpty().any { PanelAppsCache.icons[it.pkg] == null }) {
            withContext(Dispatchers.IO) {
                val pm = ctx.packageManager
                var acc = PanelAppsCache.icons
                var n = 0
                for (a in PanelAppsCache.apps.orEmpty()) {
                    if (acc[a.pkg] == null) {
                        val b = runCatching { drawableToBitmap(pm.getApplicationIcon(a.pkg)).asImageBitmap() }.getOrNull()
                        if (b != null) acc = acc + (a.pkg to b)
                    }
                    n++
                    if (n % 8 == 0) withContext(Dispatchers.Main) { PanelAppsCache.icons = acc; icons = acc }
                }
                withContext(Dispatchers.Main) { PanelAppsCache.icons = acc; icons = acc }
            }
        }
    }
    val shown = remember(apps, query) {
        val l = apps.orEmpty()
        if (query.isBlank()) l else l.filter { it.name.contains(query, true) || it.pkg.contains(query, true) }
    }
    failure?.let { reason -> InstallFailedDialog(reason) { failure = null } }
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        BasicTextField(
            value = query,
            onValueChange = { query = it },
            singleLine = true,
            textStyle = androidx.compose.ui.text.TextStyle(color = HP_TEXT, fontSize = 12.sp),
            cursorBrush = SolidColor(HP_ACCENT),
            modifier = Modifier.fillMaxWidth().testTag("phone-apps-search"),
            decorationBox = { inner ->
                Box(
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(HP_CHIP)
                        .padding(horizontal = 10.dp, vertical = 8.dp),
                    contentAlignment = Alignment.CenterStart,
                ) {
                    if (query.isEmpty()) Text(stringResource(R.string.phone_apps_search), color = HP_DIM, fontSize = 12.sp)
                    inner()
                }
            },
        )
        Column(Modifier.heightIn(max = 300.dp).verticalScroll(rememberScrollState())) {
            if (apps == null) Text(stringResource(R.string.phone_apps_loading), color = HP_DIM, fontSize = 12.sp)
            else if (shown.isEmpty()) Text(stringResource(R.string.phone_apps_empty), color = HP_DIM, fontSize = 12.sp)
            shown.forEach { a ->
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    modifier = Modifier.fillMaxWidth().padding(vertical = 3.dp)
                        .clip(RoundedCornerShape(12.dp)).background(Color(0xFF1B2230))
                        .padding(horizontal = 10.dp, vertical = 8.dp),
                ) {
                    val ico = icons[a.pkg]
                    if (ico != null) Image(ico, null, Modifier.size(30.dp).clip(RoundedCornerShape(8.dp)))
                    else Box(Modifier.size(30.dp).clip(RoundedCornerShape(8.dp)).background(HP_CHIP))
                    Column(Modifier.weight(1f)) {
                        Text(a.name, color = HP_TEXT, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text(
                            stringResource(R.string.phone_apps_size_mb, String.format(Locale.US, "%.1f", a.sizeBytes / 1024.0 / 1024.0)),
                            color = HP_DIM, fontSize = 11.sp,
                        )
                    }
                    Box(
                        Modifier.clip(RoundedCornerShape(50)).background(HP_CHIP)
                            .clickable(enabled = installing == null && a.pkg !in installed) {
                                installing = a.pkg
                                // Installing blocks (guest shell, pm): never on the main thread.
                                scope.launch(Dispatchers.IO) {
                                    val o = ApkInstaller.installPhoneApp(ctx, a.pkg, state.containerId)
                                    withContext(Dispatchers.Main) {
                                        installing = null
                                        when (o) {
                                            is ApkInstaller.Outcome.Installed -> {
                                                installed = installed + a.pkg
                                                Toast.makeText(
                                                    ctx, ctx.getString(R.string.phone_apps_installed_toast, o.label), Toast.LENGTH_SHORT,
                                                ).show()
                                            }
                                            is ApkInstaller.Outcome.Failed -> failure = o.reason
                                        }
                                    }
                                }
                            }
                            .padding(horizontal = 12.dp, vertical = 6.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            when {
                                installing == a.pkg -> stringResource(R.string.phone_apps_installing)
                                a.pkg in installed -> stringResource(R.string.phone_apps_installed)
                                else -> stringResource(R.string.phone_apps_install)
                            },
                            color = HP_ACCENT, fontSize = 12.sp,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun ToolRow(icon: ImageVector, accent: Color, title: String, subtitle: String, action: String, tag: String, onClick: () -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        modifier = Modifier.fillMaxWidth().padding(vertical = 2.dp)
            .clip(RoundedCornerShape(12.dp)).background(Color(0xFF1B2230))
            .clickable(onClick = onClick)
            .testTag(tag)
            .padding(horizontal = 10.dp, vertical = 8.dp),
    ) {
        Box(Modifier.size(32.dp).clip(RoundedCornerShape(50)).background(accent.copy(alpha = 0.18f)), contentAlignment = Alignment.Center) {
            Icon(icon, null, Modifier.size(17.dp), tint = accent)
        }
        Column(Modifier.weight(1f)) {
            Text(title, color = HP_TEXT, fontSize = 13.sp)
            Text(subtitle, color = HP_DIM, fontSize = 11.sp)
        }
        Text(action, color = HP_ACCENT, fontSize = 12.sp)
    }
}

private fun readPanelDiagnostics(containerId: String, ctx: Context): String {
    val dir = Vm.containerDir(ctx, containerId)
    fun tail(f: File, n: Int): String =
        if (!f.exists()) ctx.getString(R.string.diag_none) else f.readText().lines().takeLast(n).joinToString("\n")
    fun proc(p: String): String = runCatching { File(p).readText().trim() }.getOrDefault("?")
    val c = Library.containers(ctx.filesDir).firstOrNull { it.id == containerId }
    return buildString {
        appendLine(ctx.getString(R.string.diag_header))
        appendLine("Android ${c?.androidApi ?: "?"} · ${c?.name ?: containerId}")
        val upMs = SystemClock.elapsedRealtime()
        appendLine(ctx.getString(R.string.diag_uptime, "${upMs / 3600000}h ${(upMs % 3600000) / 60000}m"))
        val load = proc("/proc/loadavg").let { if (it == "?") ctx.getString(R.string.diag_na) else it }
        appendLine(ctx.getString(R.string.diag_load, load))
        appendLine()
        appendLine(ctx.getString(R.string.diag_engine))
        appendLine("== supervisor.log ==")
        appendLine(tail(File(dir, "log/supervisor.log"), 40))
        appendLine()
        appendLine(ctx.getString(R.string.diag_kernel))
        appendLine(tail(File(dir, "log/kmsg.log"), 80))
    }
}

@Composable
private fun DiagView(text: String, ctx: Context, onClose: () -> Unit, onReload: () -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                stringResource(R.string.diag_title), color = HP_TEXT, fontSize = 15.sp, fontWeight = FontWeight.SemiBold,
                modifier = Modifier.weight(1f),
            )
            PanelBadge(stringResource(R.string.diag_close)) { onClose() }
        }
        Box(
            Modifier.fillMaxWidth().heightIn(max = 300.dp).clip(RoundedCornerShape(12.dp))
                .background(Color(0xFF151A22)).padding(8.dp),
        ) {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                Text(text, color = HP_TEXT, fontSize = 10.sp)
            }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Box(
                Modifier.weight(1f).clip(RoundedCornerShape(50)).background(Color(0xFF3D6AE0))
                    .clickable {
                        ctx.getSystemService(ClipboardManager::class.java)
                            ?.setPrimaryClip(android.content.ClipData.newPlainText(ctx.getString(R.string.diag_clip_label), text))
                    }.padding(vertical = 9.dp),
                contentAlignment = Alignment.Center,
            ) { Text(stringResource(R.string.diag_copy), color = Color.White, fontSize = 13.sp) }
            Box(
                Modifier.weight(1f).clip(RoundedCornerShape(50)).background(HP_CHIP)
                    .clickable(onClick = onReload).padding(vertical = 9.dp),
                contentAlignment = Alignment.Center,
            ) { Text(stringResource(R.string.diag_reload), color = HP_TEXT, fontSize = 13.sp) }
        }
    }
}

@Composable
private fun PanelBadge(label: String, onClick: () -> Unit) {
    Text(
        label, color = HP_TEXT, fontSize = 11.sp,
        modifier = Modifier.clip(RoundedCornerShape(50)).background(HP_CHIP)
            .clickable(onClick = onClick).padding(horizontal = 9.dp, vertical = 5.dp),
        maxLines = 1,
    )
}

@Composable
private fun ToolsTab(state: DisplayMenuState, actions: DisplayMenuActions, close: () -> Unit) {
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    var status by remember { mutableStateOf<String?>(null) }
    var diag by remember { mutableStateOf<String?>(null) }

    fun reloadDiag() {
        scope.launch(Dispatchers.IO) {
            val t = readPanelDiagnostics(state.containerId, ctx)
            withContext(Dispatchers.Main) { diag = t }
        }
    }

    if (diag != null) {
        DiagView(diag!!, ctx, onClose = { diag = null }, onReload = { reloadDiag() })
        return
    }

    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        ToolRow(
            NbIcons.Download, Color(0xFF8AB4FF), stringResource(R.string.tool_install_app),
            stringResource(R.string.tool_install_detail), stringResource(R.string.tool_install_action),
            tag = "tool-install-app",
        ) { close(); actions.installApp() }
        ToolRow(
            NbIcons.Screenshot, Color(0xFFFFB74D), stringResource(R.string.tool_capture),
            stringResource(R.string.tool_capture_detail), stringResource(R.string.tool_capture_action),
            tag = "tool-capture",
        ) { close(); actions.screenshot() }
        ToolRow(
            NbIcons.Stats, Color(0xFF7FD6C2), stringResource(R.string.tool_stats),
            stringResource(R.string.tool_stats_detail), stringResource(R.string.tool_view),
            tag = "tool-stats",
        ) { close(); actions.stats() }
        ToolRow(
            NbIcons.Speed, Color(0xFF7FD6C2), stringResource(R.string.tool_fps),
            stringResource(if (state.fpsHud) R.string.tool_fps_detail_on else R.string.tool_fps_detail_off),
            stringResource(if (state.fpsHud) R.string.tool_toggle_on else R.string.tool_toggle_off),
            tag = "tool-fps",
        ) { actions.toggleFpsHud() }
        ToolRow(
            Icons.Filled.Settings, Color(0xFF93A0AD), stringResource(R.string.tool_settings),
            stringResource(R.string.tool_settings_detail), stringResource(R.string.tool_open),
            tag = "tool-settings",
        ) { close(); actions.openSettings() }
        ToolRow(
            PanelCopyIcon, Color(0xFF7FD6C2), stringResource(R.string.tool_clipboard),
            stringResource(R.string.tool_clipboard_detail), stringResource(R.string.tool_send),
            tag = "tool-clipboard",
        ) {
            val text = ctx.getSystemService(ClipboardManager::class.java)
                ?.primaryClip?.takeIf { it.itemCount > 0 }
                ?.getItemAt(0)?.coerceToText(ctx)?.toString()
            if (text.isNullOrEmpty()) status = ctx.getString(R.string.tool_clipboard_empty)
            else {
                VmClient.offerClipboard(state.containerId, text)
                status = ctx.getString(R.string.tool_clipboard_sent)
            }
        }
        ToolRow(
            PanelBugIcon, Color(0xFF8AB4FF), stringResource(R.string.tool_diagnostics),
            stringResource(R.string.tool_diagnostics_detail), stringResource(R.string.tool_view),
            tag = "tool-diagnostics",
        ) { reloadDiag() }
        status?.let { Text(it, color = HP_ACCENT, fontSize = 11.sp) }
    }
}

private fun drawableToBitmap(d: android.graphics.drawable.Drawable): android.graphics.Bitmap {
    val size = 96
    val bmp = android.graphics.Bitmap.createBitmap(size, size, android.graphics.Bitmap.Config.ARGB_8888)
    val c = android.graphics.Canvas(bmp)
    d.setBounds(0, 0, size, size)
    d.draw(c)
    return bmp
}
