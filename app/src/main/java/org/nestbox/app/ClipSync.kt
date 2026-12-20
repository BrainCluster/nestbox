package org.nestbox.app

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.net.LocalSocket
import android.net.LocalSocketAddress
import android.os.Handler
import android.os.Looper
import android.util.Log
import java.io.File
import java.io.IOException
import kotlin.concurrent.thread

/**
 * Shares the clipboard between the phone and the guest (card X3,
 * docs/specs/clipboard-keyboard.md), over the container's `clip` socket.
 *
 * - Guest to phone: whenever an app in the guest copies text, it becomes
 *   the phone's clipboard.
 * - Phone to guest: when the guest's screen gets the focus, and while it
 *   has it, the phone's clipboard text becomes the guest's, so that pasting
 *   in the guest pastes it. The UI process reads it ([newPhoneClip]) and
 *   the :vm process sends it ([offerText]). Android lets an app read the clipboard only
 *   while it has the focus, and that is also the only time the user can
 *   paste into the guest.
 *
 * Packets on the socket are [PACKET_TAG] and then UTF-8 text (nb-abi
 * `devipc::CLIP_SOCK`).
 */
object ClipSync {
    private const val TAG = "NestboxClip"
    private const val PACKET_TAG = 'c'.code.toByte()
    /** nb-abi devipc::CLIP_MAX. */
    private const val MAX = 128 * 1024
    private const val LABEL = "Nestbox guest"

    @Volatile
    private var worker: Thread? = null

    @Volatile
    private var socket: LocalSocket? = null

    /** The text both sides last agreed on; never sent back where it came from. */
    @Volatile
    private var shared: String? = null

    /** UI process (main thread): timestamp of the phone clip last looked at, per virtual phone. */
    private val seenStamps = HashMap<String, Long>()

    private val main = Handler(Looper.getMainLooper())

    @Synchronized
    fun connect(context: Context, clipSocket: File) {
        disconnect()
        val app = context.applicationContext
        worker = thread(name = "nb-clip") {
            val me = Thread.currentThread()
            var s: LocalSocket? = null
            while (worker === me && s == null) {
                val c = LocalSocket(LocalSocket.SOCKET_SEQPACKET)
                try {
                    c.connect(LocalSocketAddress(clipSocket.path, LocalSocketAddress.Namespace.FILESYSTEM))
                    s = c
                } catch (_: IOException) {
                    c.close()
                    Thread.sleep(200)
                }
            }
            if (s == null) return@thread
            socket = s
            try {
                receive(app, s, me)
            } catch (e: IOException) {
                if (worker === me) Log.w(TAG, "clipboard sharing stopped: $e")
            } finally {
                try {
                    s.close()
                } catch (_: IOException) {
                }
                if (socket === s) socket = null
            }
        }
    }

    @Synchronized
    fun disconnect() {
        worker = null
        try {
            socket?.close()
        } catch (_: IOException) {
        }
        socket = null
    }

    private fun receive(app: Context, s: LocalSocket, me: Thread) {
        val input = s.inputStream
        val buf = ByteArray(MAX + 2)
        var first = true
        while (worker === me) {
            val n = input.read(buf)
            if (n <= 0) break
            if (buf[0] != PACKET_TAG) continue
            val text = String(buf, 1, n - 1, Charsets.UTF_8)
            if (first) {
                // What the guest had before we connected: not news.
                first = false
                shared = text
                continue
            }
            shared = text
            Log.i(TAG, "the guest copied ${text.length} characters")
            main.post { setPhoneClip(app, text) }
        }
    }

    private fun setPhoneClip(app: Context, text: String) {
        val cm = app.getSystemService(ClipboardManager::class.java) ?: return
        cm.setPrimaryClip(ClipData.newPlainText(LABEL, text))
    }

    /**
     * UI process: the phone's clipboard text if it changed since the last
     * look, else null. Call on the main thread while an activity of the app
     * has the focus, and pass the result to the :vm process
     * (`IVmService.offerClipboard`). Per virtual phone ([phone]): one that
     * comes to the front gets the clip the others already have (card P5).
     */
    fun newPhoneClip(context: Context, phone: String = ""): String? {
        val cm = context.getSystemService(ClipboardManager::class.java) ?: return null
        val desc = cm.primaryClipDescription ?: return null
        // Reading another app's clip makes Android tell the user that
        // Nestbox read it; only read when it is new.
        if (desc.timestamp == seenStamps[phone]) return null
        seenStamps[phone] = desc.timestamp
        val clip = cm.primaryClip ?: return null
        if (clip.itemCount == 0) return null
        return clip.getItemAt(0).coerceToText(context)?.toString()
    }

    /** :vm process: gives the guest [text] unless it is what the guest already has. */
    fun offerText(text: String) {
        val s = socket ?: return
        if (text == shared) return
        shared = text
        val bytes = text.toByteArray(Charsets.UTF_8)
        var len = minOf(bytes.size, MAX)
        // Cut at a character: continuation bytes are 0b10xx_xxxx.
        while (len < bytes.size && len > 0 && bytes[len].toInt() and 0xc0 == 0x80) len--
        val packet = ByteArray(1 + len)
        packet[0] = PACKET_TAG
        System.arraycopy(bytes, 0, packet, 1, packet.size - 1)
        thread(name = "nb-clip-send") {
            try {
                s.outputStream.write(packet)
                Log.i(TAG, "gave the guest ${text.length} characters")
            } catch (e: IOException) {
                Log.w(TAG, "cannot give the guest the clipboard: $e")
            }
        }
    }
}
