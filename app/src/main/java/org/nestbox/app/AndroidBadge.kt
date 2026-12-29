package org.nestbox.app

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

/** The Android robot's green. */
private val ANDROID_GREEN = Color(0xFF3DDC84)

/**
 * The Android robot's head with the version under it ("5.1"), next to a
 * ROM and on a virtual phone's card (settings-logs.md section 6). The
 * robot is Google's, shared under CC BY 3.0 (credited in the licences).
 */
@Composable
fun AndroidBadge(
    api: Int,
    modifier: Modifier = Modifier,
    size: Dp = 36.dp,
    /** On a dark picture whatever the theme: the version in light gray. */
    darkBackground: Boolean = false,
) {
    val version = Library.androidVersion(api)
    val description = version?.let { stringResource(R.string.android_badge_description, it) } ?: "Android"
    Column(
        modifier
            .width(size + 8.dp)
            .testTag("android-badge")
            .semantics { contentDescription = description },
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        RobotHead(Modifier.size(size, size * 0.62f))
        Text(
            version ?: "?",
            style = MaterialTheme.typography.labelMedium,
            fontWeight = FontWeight.Bold,
            color = if (darkBackground) Color(0xFFBEC9C6) else MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

/** The head: a half disc with two antennae, its eyes cut out. */
@Composable
private fun RobotHead(modifier: Modifier) {
    // Offscreen, so the eyes clear the head rather than paint on it.
    Canvas(modifier.graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen)) {
        val w = size.width
        val u = w / 24f
        // The half disc, 20 wide, its flat side at the bottom.
        val r = 10f * u
        val cx = w / 2f
        val base = size.height - 0.5f * u
        drawArc(
            ANDROID_GREEN,
            startAngle = 180f,
            sweepAngle = 180f,
            useCenter = true,
            topLeft = Offset(cx - r, base - r),
            size = Size(2 * r, 2 * r),
        )
        // The antennae, leaning out from the top of the head.
        val stroke = 1.4f * u
        drawLine(ANDROID_GREEN, Offset(cx - 4.6f * u, base - 8.2f * u), Offset(cx - 7.2f * u, base - 12.6f * u), stroke, StrokeCap.Round)
        drawLine(ANDROID_GREEN, Offset(cx + 4.6f * u, base - 8.2f * u), Offset(cx + 7.2f * u, base - 12.6f * u), stroke, StrokeCap.Round)
        // The eyes.
        val eye = 1.25f * u
        drawCircle(Color.Black, eye, Offset(cx - 4.4f * u, base - 4.2f * u), blendMode = BlendMode.Clear)
        drawCircle(Color.Black, eye, Offset(cx + 4.4f * u, base - 4.2f * u), blendMode = BlendMode.Clear)
    }
}
