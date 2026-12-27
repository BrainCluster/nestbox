package org.nestbox.app

import android.content.Context
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.util.Locale

/**
 * The FPS display preference. Off by default; the menu over a running
 * virtual phone turns it on and off, and the choice is remembered here.
 */
object FpsHud {
    private const val PREFS = "fps_hud"
    private const val KEY_ENABLED = "enabled"

    fun isEnabled(context: Context): Boolean =
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getBoolean(KEY_ENABLED, false)

    fun setEnabled(context: Context, enabled: Boolean) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
            .putBoolean(KEY_ENABLED, enabled).apply()
    }

    /**
     * Turns successive [VmStats.Sample]s into a CPU percentage for the guest,
     * the same figure the stats dialog shows: percent of all cores.
     */
    class CpuSampler {
        private var before: VmStats.Sample? = null

        /** -1 until two samples are available. */
        fun sample(s: VmStats.Sample): Int {
            val b = before
            before = s
            if (b == null) return -1
            val share = VmStats.cpuPercent(b, s) ?: return -1
            return Math.round(share).toInt().coerceIn(0, 100)
        }
    }
}

/** The HUD green, readable on either background. */
private val HudGreen = Color(0xFF9FD6A8)

/**
 * A small dark pill over the guest's screen: FPS, frame time and CPU %.
 * [fps] is the guest's frames per second (-1 before the first sample);
 * [cpuPercent] is the share of all cores the guest used in the last second
 * (-1 before the first sample).
 */
@Composable
fun FpsDisplay(fps: Int, cpuPercent: Int, modifier: Modifier = Modifier) {
    val cpu = cpuPercent.coerceAtLeast(0)
    Row(
        modifier
            .clip(RoundedCornerShape(14.dp))
            .background(Color(0xCC0D0D11))
            .border(1.dp, HudGreen.copy(alpha = 0.45f), RoundedCornerShape(14.dp))
            .padding(horizontal = 10.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(NbIcons.Speed, contentDescription = null, tint = HudGreen, modifier = Modifier.size(14.dp))
        val text = when {
            fps > 0 -> stringResource(R.string.hud_fps, fps, String.format(Locale.US, "%.1f", 1000f / fps), cpu)
            fps == 0 -> stringResource(R.string.hud_fps_zero, cpu)
            else -> stringResource(R.string.hud_connecting, cpu)
        }
        Text(text, color = HudGreen, fontSize = 11.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
    }
}

/**
 * The FPS display over the guest's screen, at the top left below the camera
 * cutout. The Box fills the screen but does not take touches: only the pill
 * itself is drawn, the rest goes through to the guest.
 */
@Composable
fun FpsDisplayOverlay(fps: Int, cpuPercent: Int) {
    Box(Modifier.fillMaxSize()) {
        FpsDisplay(
            fps,
            cpuPercent,
            Modifier.align(Alignment.TopStart).padding(start = 14.dp, top = 48.dp),
        )
    }
}
