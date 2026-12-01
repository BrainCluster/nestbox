package org.nestbox.app

import android.content.pm.ApplicationInfo
import android.graphics.SurfaceTexture
import android.util.Log
import android.view.Surface
import android.view.TextureView
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import java.io.IOException

/**
 * A running guest's screen, small, on its card on the home screen
 * (display-input.md section 12): the renderer draws into it in GPU mode,
 * a [SoftwarePresenter] at ten frames a second in software mode. A tap
 * opens the full display. Turned as the guest is turned, like the
 * display (section 11).
 */
@Composable
fun GuestPreview(
    status: VmStateMachine.Status,
    onOpen: () -> Unit,
    modifier: Modifier = Modifier,
    height: Dp = 200.dp,
) {
    val context = LocalContext.current
    val id = status.containerId ?: return
    val portrait = status.width <= status.height
    var rotation by remember(id) { mutableIntStateOf(0) }
    // The guest's rotation, as NestboxDisplay writes it.
    LaunchedEffect(id, portrait) {
        if (!portrait) return@LaunchedEffect
        while (true) {
            val r = withContext(Dispatchers.IO) {
                try {
                    GuestFiles.rotationFile(context, id).readText().trim().toInt()
                } catch (_: Exception) {
                    -1
                }
            }
            if (r in 0..3) rotation = r
            delay(500)
        }
    }
    val (w, h) = if (rotation % 2 == 1) status.height to status.width else status.width to status.height
    val aspect = if (w > 0 && h > 0) w.toFloat() / h else 9f / 16f
    val debuggable = context.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0

    Box(
        modifier
            .height(height)
            .aspectRatio(aspect)
            .clip(RoundedCornerShape(8.dp))
            .background(Color.Black)
            .testTag("guest-preview"),
    ) {
        // A new view for each rotation: it attaches with that rotation.
        androidx.compose.runtime.key(rotation, status.gpu) {
            val preview = remember { PreviewSurface(status, rotation, debuggable, id, context) }
            // Hidden behind the display, the view keeps its surface: let
            // the guest go while the home screen is stopped, and take it
            // back when it starts again.
            val lifecycle = androidx.compose.ui.platform.LocalLifecycleOwner.current.lifecycle
            androidx.compose.runtime.DisposableEffect(lifecycle, preview) {
                val observer = androidx.lifecycle.LifecycleEventObserver { _, event ->
                    when (event) {
                        androidx.lifecycle.Lifecycle.Event.ON_START -> preview.resume()
                        androidx.lifecycle.Lifecycle.Event.ON_STOP -> preview.pause()
                        else -> {}
                    }
                }
                lifecycle.addObserver(observer)
                onDispose {
                    lifecycle.removeObserver(observer)
                    preview.pause()
                }
            }
            AndroidView(
                factory = { ctx -> TextureView(ctx).apply { surfaceTextureListener = preview } },
                modifier = Modifier.fillMaxSize(),
            )
        }
        // Above the view, which would take the touch.
        Box(
            Modifier
                .fillMaxSize()
                .clickable(onClick = onOpen)
                .semantics { contentDescription = "Open the virtual phone" },
        )
    }
}

/** Shows the guest on a [TextureView]'s surface while it exists. */
private class PreviewSurface(
    private val status: VmStateMachine.Status,
    private val rotation: Int,
    private val debuggable: Boolean,
    private val id: String,
    private val context: android.content.Context,
) : TextureView.SurfaceTextureListener {
    private var surface: Surface? = null
    private var token = 0
    /** The view's texture and size while it has one. */
    private var texture: SurfaceTexture? = null
    private var size = 0 to 0
    private var paused = false

    fun pause() {
        paused = true
        hide()
    }

    fun resume() {
        paused = false
        texture?.let { show(it, size.first, size.second) }
    }
    private var link: GuestLink? = null
    private var presenter: SoftwarePresenter? = null

    private fun show(texture: SurfaceTexture, width: Int, height: Int) {
        hide()
        this.texture = texture
        size = width to height
        if (paused) return
        val s = Surface(texture)
        surface = s
        if (status.gpu) {
            // The renderer turns the frame clockwise; the guest's rotation
            // turns it counterclockwise (as DisplayActivity).
            token = VmClient.attachSurface(s, width, height, (360 - 90 * rotation) % 360)
        } else {
            val l = try {
                GuestLink.connect(Vm.hostSocket(context, id))
            } catch (e: IOException) {
                Log.w(Vm.TAG, "preview: no guest to show", e)
                return
            }
            link = l
            presenter = SoftwarePresenter(l, s, showStats = false, minIntervalMs = 100).also {
                it.rotation = rotation
                it.start()
            }
        }
    }

    private fun hide() {
        if (token != 0) VmClient.detachSurface(token)
        token = 0
        presenter?.stop()
        presenter = null
        link?.close()
        link = null
        surface?.release()
        surface = null
    }

    override fun onSurfaceTextureAvailable(texture: SurfaceTexture, width: Int, height: Int) =
        show(texture, width, height)

    override fun onSurfaceTextureSizeChanged(texture: SurfaceTexture, width: Int, height: Int) =
        show(texture, width, height)

    override fun onSurfaceTextureDestroyed(texture: SurfaceTexture): Boolean {
        hide()
        this.texture = null
        return true
    }

    override fun onSurfaceTextureUpdated(texture: SurfaceTexture) {}
}
