package org.nestbox.app

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

/** What the stats show besides the numbers they read (display-input.md section 14). */
data class StatsHeader(
    val name: String,
    val androidApi: Int = 0,
    val screen: Library.Screen? = null,
    val gpu: Boolean? = null,
    /** The virtual phone's storage, if counted. */
    val storageBytes: Long? = null,
)

/**
 * A running virtual phone's memory, processor and storage, read again
 * every [intervalMs] while it is open. [sampler] runs off the main thread;
 * null while there is nothing to read.
 */
@Composable
fun VmStatsDialog(
    header: StatsHeader,
    sampler: () -> VmStats.Sample?,
    onDismiss: () -> Unit,
    intervalMs: Long = 2000,
) {
    var now by remember { mutableStateOf<VmStats.Sample?>(null) }
    var cpu by remember { mutableStateOf<Double?>(null) }
    LaunchedEffect(Unit) {
        var before: VmStats.Sample? = null
        while (true) {
            val s = withContext(Dispatchers.IO) { sampler() }
            if (s != null) {
                before?.let { cpu = VmStats.cpuPercent(it, s) }
                now = s
                before = s
            }
            delay(intervalMs)
        }
    }
    AlertDialog(
        onDismissRequest = onDismiss,
        icon = { Icon(NbIcons.Stats, contentDescription = null) },
        title = { Text(header.name, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        text = {
            Column(
                Modifier.verticalScroll(rememberScrollState()).testTag("stats"),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                val s = now
                Text(
                    listOfNotNull(
                        Library.androidVersion(header.androidApi)?.let { stringResource(R.string.home_android_version, it) },
                        s?.uptimeMs()?.let { stringResource(R.string.stats_running_for, formatDuration(it)) },
                    ).joinToString(" · "),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                if (s == null) {
                    Text(stringResource(R.string.stats_reading), modifier = Modifier.padding(top = 8.dp))
                    return@Column
                }

                Heading(stringResource(R.string.stats_memory))
                StatRow(stringResource(R.string.menu_virtual_phone), stringResource(R.string.stats_processes, formatKb(s.guestMemKb), s.guest.size), "stats-guest-memory")
                s.service?.let { StatRow(stringResource(R.string.stats_service), formatKb(it.memKb), "stats-service-memory") }
                if (s.phoneTotalKb > 0) {
                    StatRow(stringResource(R.string.stats_free_phone), stringResource(R.string.stats_free_of, formatKb(s.phoneAvailKb), formatKb(s.phoneTotalKb)), "stats-phone-memory")
                    LinearProgressIndicator(
                        progress = { 1f - s.phoneAvailKb.toFloat() / s.phoneTotalKb },
                        modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp),
                    )
                }

                Heading(stringResource(R.string.stats_processor))
                StatRow(
                    stringResource(R.string.menu_virtual_phone),
                    cpu?.let { stringResource(R.string.stats_cpu, (if (it < 10) "%.1f" else "%.0f").format(it), VmStats.cpus) } ?: stringResource(R.string.stats_measuring),
                    "stats-cpu",
                )

                val top = s.top(5)
                if (top.isNotEmpty()) {
                    Heading(stringResource(R.string.stats_most_memory))
                    for (p in top) StatRow(VmStats.displayName(p.name), formatKb(p.memKb))
                }

                Heading(stringResource(R.string.menu_virtual_phone))
                header.screen?.let { StatRow(stringResource(R.string.stats_screen), stringResource(R.string.stats_screen_value, it.width, it.height, it.dpi)) }
                header.gpu?.let { StatRow(stringResource(R.string.stats_drawing), stringResource(if (it) R.string.stats_gpu else R.string.stats_software)) }
                header.storageBytes?.let { StatRow(stringResource(R.string.stats_storage), formatBytes(it)) }
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_close)) } },
    )
}

@Composable
private fun Heading(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.titleSmall,
        color = MaterialTheme.colorScheme.primary,
        modifier = Modifier.padding(top = 12.dp),
    )
}

@Composable
private fun StatRow(label: String, value: String, tag: String? = null) {
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(
            label,
            style = MaterialTheme.typography.bodyMedium,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        Text(
            value,
            style = MaterialTheme.typography.bodyMedium,
            fontWeight = FontWeight.Medium,
            modifier = if (tag != null) Modifier.testTag(tag) else Modifier,
        )
    }
}

fun formatKb(kb: Long): String = formatBytes(kb * 1024)

/** "45 s", "12 min", "2 h 5 min". */
fun formatDuration(ms: Long): String {
    val s = ms / 1000
    return when {
        s < 60 -> "$s s"
        s < 3600 -> "${s / 60} min"
        else -> "${s / 3600} h ${s % 3600 / 60} min"
    }
}
