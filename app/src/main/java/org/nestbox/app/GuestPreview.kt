package org.nestbox.app

import android.content.pm.ApplicationInfo
import android.graphics.SurfaceTexture
import android.util.Log
import android.view.Surface
import android.view.TextureView
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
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
) {
    val context = LocalContext.current
    val openDescription = stringResource(R.string.preview_open_virtual_phone)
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
            .aspectRatio(aspect)
            .clip(RoundedCornerShape(8.dp))
            .background(Color.Black)
            .testTag("guest-preview"),
    ) {
        // A new view for each rotation: it attaches with that rotation.
        androidx.compose.runtime.key(rotation, status.rendered) {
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
                factory = { ctx -> TextureView(ctx).apply { surfaceTextureListener = preview; preview.view = this } },
                modifier = Modifier.fillMaxSize(),
            )
        }
        // Above the view, which would take the touch.
        Box(
            Modifier
                .fillMaxSize()
                .clickable(onClick = onOpen)
                .semantics { contentDescription = openDescription },
        )
    }
}

/**
 * A stopped virtual phone's screen when last seen ([LastScreen]), dimmed;
 * nothing if it has never been shown. Read again when [refresh] changes.
 * Both fill as much of the space they are given as their shape allows.
 */
@Composable
fun LastScreenImage(id: String, refresh: Any?) {
    val context = LocalContext.current
    val lastDescription = stringResource(R.string.preview_last_screen)
    val image by produceState<ImageBitmap?>(null, id, refresh) {
        value = withContext(Dispatchers.IO) { LastScreen.load(context, id)?.asImageBitmap() }
    }
    val i = image ?: return
    Image(
        i,
        contentDescription = lastDescription,
        contentScale = ContentScale.Fit,
        modifier = Modifier
            .aspectRatio(i.width.toFloat() / i.height)
            .clip(RoundedCornerShape(8.dp))
            .alpha(0.5f)
            .testTag("last-screen"),
    )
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
    /** The view, for [keep]. */
    var view: TextureView? = null
    /** A guest frame has been drawn since the last [keep]. */
    private var drawn = false
    /**
     * The view's picture every [GRAB_MS], for [keep] when the guest has
     * gone blank by then (it is shutting down).
     */
    private var latest: android.graphics.Bitmap? = null
    private var lastGrab = 0L

    fun pause() {
        keep()
        paused = true
        hide()
    }

    /** Keeps what the view shows as the guest's last screen. */
    private fun keep() {
        val v = view ?: return
        if (!drawn || !v.isAvailable) return
        drawn = false
        val now = v.bitmap
        val b = if (now != null && !LastScreen.isBlank(now)) {
            now
        } else {
            now?.recycle()
            latest?.let { it.copy(it.config ?: android.graphics.Bitmap.Config.ARGB_8888, false) }
        }
        b?.let { LastScreen.save(context, id, it) }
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
        if (status.rendered) {
            // The renderer turns the frame clockwise; the guest's rotation
            // turns it counterclockwise (as DisplayActivity).
            token = VmClient.attachSurface(id, s, width, height, (360 - 90 * rotation) % 360)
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
        if (token != 0) VmClient.detachSurface(id, token)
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
        keep()
        hide()
        this.texture = null
        return true
    }

    override fun onSurfaceTextureUpdated(texture: SurfaceTexture) {
        if (paused) return
        drawn = true
        val t = android.os.SystemClock.uptimeMillis()
        if (t - lastGrab < GRAB_MS) return
        lastGrab = t
        val v = view ?: return
        val b = latest?.takeIf { it.width == v.width && it.height == v.height }
        val grabbed = if (b != null) v.getBitmap(b) else v.bitmap
        if (grabbed != null && !LastScreen.isBlank(grabbed)) latest = grabbed
    }

    private companion object {
        const val GRAB_MS = 2000L
    }
}
