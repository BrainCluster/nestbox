package org.nestbox.app

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlin.math.roundToInt

/** What the virtual phone's menu shows (display-input.md section 13). */
data class DisplayMenuState(
    /** The virtual phone's name and Android version, once read. */
    val name: String = "",
    val androidApi: Int = 0,
    val screen: Library.Screen? = null,
    /** Whether the FPS display is drawn over the guest (off by default). */
    val fpsHud: Boolean = false,
    /** The guest's live frame rate, or -1 before the first sample. */
    val fps: Int = -1,
    /** The phone's GPU draws the guest. */
    val gpu: Boolean = false,
    /** The host renderer draws the guest (the GPU or SwiftShader). */
    val rendered: Boolean = false,
    /** The container the panel reads live stats from. */
    val containerId: String = "",
    /** The app's version, for the Engine row. */
    val appVersion: String = "",
    /** The phone app being installed into the guest right now, or null. */
    val installingApp: String? = null,
    /** The phone apps installed into the guest from the Apps tab. */
    val installedApps: Set<String> = emptySet(),
) {
    /**
     * The guest's key layout maps a key to Recent apps: from Android 5.0;
     * 4.4's `Generic.kl` has no APP_SWITCH. Unknown versions get the button.
     */
    val hasRecentsKey: Boolean get() = androidApi == 0 || androidApi >= 21
}

/** What the menu asks for; DisplayActivity does it. */
interface DisplayMenuActions {
    /** Presses and releases a guest key (an evdev code, KeyMap). */
    fun guestKey(code: Int)
    fun installApp()
    /** Installs the phone app [packageName] into the guest, in the background; the result is kept. */
    fun installPhoneApp(packageName: String)
    fun screenshot()
    /** Memory, processor and storage (VmStatsDialog). */
    fun stats()
    fun openSettings()
    /** Shows or hides the FPS display over the guest; the choice is remembered. */
    fun toggleFpsHud()
    /** The home screen; the virtual phone keeps running. */
    fun backToNestbox()
    /** Stops the virtual phone (asked first). */
    fun stop()
}

/** Guest keys the menu presses (Linux input codes, as KeyMap maps them). */
object GuestKeys {
    const val BACK = 158
    const val HOME = 172
    const val APP_SWITCH = 580
}

/**
 * The virtual phone's menu, over its screen: a small handle on the left
 * edge, which can be dragged up and down, and the floating card it opens.
 * There is only this one panel. Where there is neither, touches go through
 * to the guest.
 */
@Composable
fun DisplayMenu(
    open: Boolean,
    onOpenChange: (Boolean) -> Unit,
    state: DisplayMenuState,
    actions: DisplayMenuActions,
) {
    var stopping by remember { mutableStateOf(false) }
    // The card sits in the middle of the screen, not at the top.
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.CenterStart) {
        if (!open) MenuHandle(onOpen = { onOpenChange(true) })

        AnimatedVisibility(open, enter = fadeIn(), exit = fadeOut()) {
            Box(
                Modifier
                    .fillMaxSize()
                    .background(Color.Black.copy(alpha = 0.45f))
                    .clickable(interactionSource = remember { MutableInteractionSource() }, indication = null) {
                        onOpenChange(false)
                    }
                    .testTag("menu-scrim"),
            )
        }
        AnimatedVisibility(
            open,
            enter = slideInHorizontally { -it },
            exit = slideOutHorizontally { -it },
        ) {
            Box(
                Modifier
                    .safeDrawingPadding()
                    .verticalScroll(rememberScrollState())
                    .testTag("menu-panel"),
            ) {
                InPhonePanel(state, actions, close = { onOpenChange(false) }, askStop = { stopping = true })
            }
        }
    }
    if (stopping) {
        AlertDialog(
            onDismissRequest = { stopping = false },
            title = { Text(stringResource(R.string.menu_stop_title, state.name.ifEmpty { stringResource(R.string.menu_virtual_phone) })) },
            text = { Text(stringResource(R.string.menu_stop_text)) },
            confirmButton = {
                TextButton(onClick = { stopping = false; onOpenChange(false); actions.stop() }, modifier = Modifier.testTag("confirm-stop")) {
                    Text(stringResource(R.string.menu_stop_confirm))
                }
            },
            dismissButton = { TextButton(onClick = { stopping = false }) { Text(stringResource(R.string.menu_cancel)) } },
        )
    }
}

/** The tab on the left edge that opens the menu. Faint once left alone. */
@Composable
private fun MenuHandle(onOpen: () -> Unit) {
    // Where it is, as a fraction of the height; kept while the activity lives.
    var fraction by rememberSaveable { mutableFloatStateOf(0.35f) }
    var touched by remember { mutableStateOf(0) }
    var faint by remember { mutableStateOf(false) }
    LaunchedEffect(touched) {
        faint = false
        delay(3000)
        faint = true
    }
    val alpha by animateFloatAsState(if (faint) 0.35f else 0.9f, label = "handle")
    val handleLabel = stringResource(R.string.menu_handle)
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val heightPx = constraints.maxHeight.toFloat()
        val handle = with(LocalDensity.current) { 72.dp.toPx() }
        val y = ((heightPx - handle) * fraction).roundToInt()
        Box(
            Modifier
                .offset { IntOffset(0, y) }
                .size(width = 22.dp, height = 72.dp)
                .alpha(alpha)
                .background(Color(0xE61C242C), RoundedCornerShape(topEnd = 14.dp, bottomEnd = 14.dp))
                .pointerInput(heightPx) {
                    detectVerticalDragGestures(
                        onDragStart = { touched++ },
                        onDragEnd = { touched++ },
                    ) { change, dy ->
                        change.consume()
                        fraction = (fraction + dy / (heightPx - handle)).coerceIn(0.02f, 0.98f)
                    }
                }
                .clickable(onClick = onOpen)
                .semantics { contentDescription = handleLabel }
                .testTag("menu-handle"),
            contentAlignment = Alignment.Center,
        ) {
            Box(Modifier.size(width = 4.dp, height = 28.dp).background(Color(0xFF8FE0D5), RoundedCornerShape(2.dp)))
        }
    }
}

/** Why an app from Install app… did not go in ([ApkCheck]); long, so a dialog, not a toast. */
@Composable
fun InstallFailedDialog(reason: String, onDismiss: () -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.menu_install_failed_title)) },
        text = { Text(reason, modifier = Modifier.verticalScroll(rememberScrollState())) },
        confirmButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.common_ok)) } },
        modifier = Modifier.testTag("install-failed"),
    )
}
