package org.nestbox.app

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Rect
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.view.PixelCopy
import android.view.SurfaceView
import java.io.File
import java.io.IOException
import kotlin.concurrent.thread

/**
 * The guest's screen as last seen (display-input.md section 12): kept in
 * its container when the preview or the display stops showing it, and
 * shown, dimmed, on the card of a stopped virtual phone. It stays in the
 * app's own storage and goes with the container.
 */
object LastScreen {
    /** At most this many pixels on the long side: a card's thumbnail. */
    private const val MAX_SIDE = 640

    fun file(context: Context, id: String) = File(Vm.containerDir(context, id), "last-screen.jpg")

    /**
     * Whether `bitmap` is all but black: a guest shutting down, or one whose
     * picture had not come yet. Never kept over a real picture.
     */
    fun isBlank(bitmap: Bitmap): Boolean {
        val n = 16
        for (i in 0 until n) for (j in 0 until n) {
            val c = bitmap.getPixel((bitmap.width - 1) * i / (n - 1), (bitmap.height - 1) * j / (n - 1))
            if ((c shr 16 and 0xff) + (c shr 8 and 0xff) + (c and 0xff) > 48) return false
        }
        return true
    }

    /** Keeps `bitmap` (which it recycles) as `id`'s last screen, off the calling thread. */
    fun save(context: Context, id: String, bitmap: Bitmap) {
        val f = file(context, id)
        if (isBlank(bitmap)) {
            bitmap.recycle()
            return
        }
        thread(name = "last-screen") {
            try {
                val long = maxOf(bitmap.width, bitmap.height)
                val b = if (long > MAX_SIDE) {
                    Bitmap.createScaledBitmap(bitmap, bitmap.width * MAX_SIDE / long, bitmap.height * MAX_SIDE / long, true)
                } else {
                    bitmap
                }
                val tmp = File(f.parentFile, f.name + ".tmp")
                tmp.outputStream().use { b.compress(Bitmap.CompressFormat.JPEG, 85, it) }
                if (!tmp.renameTo(f)) throw IOException("cannot rename $tmp")
                if (b !== bitmap) b.recycle()
            } catch (e: Exception) {
                Log.w(Vm.TAG, "cannot keep the last screen", e)
            } finally {
                bitmap.recycle()
            }
        }
    }

    /** `id`'s last screen, or null. Blocking: call off the main thread. */
    fun load(context: Context, id: String): Bitmap? = try {
        file(context, id).takeIf { it.exists() }?.let { BitmapFactory.decodeFile(it.path) }
    } catch (_: Exception) {
        null
    }

    /**
     * Copies the display's picture of the guest, `content` of `view`'s
     * surface (the guest's frame, without the bars around it), and keeps it.
     */
    fun copy(context: Context, id: String, view: SurfaceView, content: Rect) {
        if (content.width() <= 0 || content.height() <= 0 || !view.holder.surface.isValid) return
        val long = maxOf(content.width(), content.height())
        val scale = minOf(1f, MAX_SIDE.toFloat() / long)
        val bitmap = Bitmap.createBitmap(
            maxOf(1, (content.width() * scale).toInt()),
            maxOf(1, (content.height() * scale).toInt()),
            Bitmap.Config.ARGB_8888,
        )
        val app = context.applicationContext
        try {
            PixelCopy.request(view, content, bitmap, { result ->
                if (result == PixelCopy.SUCCESS) save(app, id, bitmap) else bitmap.recycle()
            }, Handler(Looper.getMainLooper()))
        } catch (e: IllegalArgumentException) {
            bitmap.recycle()
        }
    }
}
