package org.nestbox.app

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.Handler
import android.os.HandlerThread
import android.util.Log
import java.io.File
import java.io.IOException

/**
 * Tells the guest about the phone's network (docs/specs/network.md section 11).
 *
 * The guest's traffic uses the phone's default network whatever this says.
 * What the guest shows, and what its apps hear about going online and
 * offline, comes from the file [FILE] in the container, which the guest sees
 * in `/sys/class/net/eth0`: NestboxNet follows it from Android 5.0, and the
 * supervisor passes it on to Android 4.4. One line, `<network> <metered>`:
 * the network is a number that changes with the phone's default network (0:
 * none), metered is 0 or 1. Runs in the slot's process while a guest runs.
 */
object NetworkSync {
    private const val TAG = "NestboxNetwork"
    const val FILE = "sysnet/eth0/nestbox"

    /**
     * A phone that moves from Wi-Fi to mobile data may have no network for a
     * moment; the guest hears of a lost network only after this long.
     */
    private const val LOST_MS = 2_000L

    private var session: Session? = null

    /** Writes the current state, then follows changes. Main thread. */
    fun connect(context: Context, containerDir: File) {
        disconnect()
        session = Session(context.applicationContext, containerDir)
    }

    /** Main thread. */
    fun disconnect() {
        session?.close()
        session = null
    }

    private class Session(context: Context, private val dir: File) {
        private val manager = context.getSystemService(ConnectivityManager::class.java)
        private val thread = HandlerThread("nb-network").apply { start() }
        private val handler = Handler(thread.looper)
        private val lost = Runnable { write(OFFLINE) }

        private val callback = object : ConnectivityManager.NetworkCallback() {
            // Comes at registration and right after onAvailable as well.
            override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) {
                handler.removeCallbacks(lost)
                write(line(network.networkHandle, caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)))
            }

            override fun onLost(network: Network) {
                handler.removeCallbacks(lost)
                handler.postDelayed(lost, LOST_MS)
            }
        }

        init {
            // Before the guest starts; the callback says nothing when there is no network.
            val now = manager.activeNetwork
            val caps = now?.let { manager.getNetworkCapabilities(it) }
            write(
                if (now == null || caps == null) OFFLINE
                else line(now.networkHandle, caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)),
            )
            manager.registerDefaultNetworkCallback(callback, handler)
        }

        fun close() {
            manager.unregisterNetworkCallback(callback)
            handler.removeCallbacksAndMessages(null)
            thread.quitSafely()
        }

        /** Whole or not at all: a rename, which the guest's watch reports once. */
        private fun write(text: String) {
            val f = File(dir, FILE)
            try {
                if (f.exists() && f.readText() == text) return
                f.parentFile?.mkdirs()
                val tmp = File(dir, "network.tmp")
                tmp.writeText(text)
                if (!tmp.renameTo(f)) throw IOException("rename to $f failed")
                Log.i(TAG, "the guest's network: ${text.trim()}")
            } catch (e: IOException) {
                Log.w(TAG, "cannot write $f: $e")
            }
        }
    }

    internal const val OFFLINE = "0 0\n"

    /** The file's line for a network; never the number of "none". */
    internal fun line(handle: Long, notMetered: Boolean): String =
        "${if (handle == 0L) 1L else handle} ${if (notMetered) 0 else 1}\n"
}
