package org.nestbox.app

import android.net.LocalSocket
import android.net.LocalSocketAddress
import android.system.Os
import android.system.OsConstants
import android.system.StructPollfd
import android.util.Log
import java.io.File
import java.io.FileInputStream
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.channels.FileChannel
import java.util.concurrent.Executors

/**
 * The display's connection to the supervisor (docs/specs/display-input.md):
 * the guest's framebuffer, mapped read-only, and a channel for input.
 */
class GuestLink private constructor(
    private val socket: LocalSocket,
    private val pixels: ByteBuffer,
    val width: Int,
    val height: Int,
    private val trailer: Int,
) : AutoCloseable {
    companion object {
        private const val MAGIC = 0x3142464e // "NFB1"
        private const val TRAILER_LEN = 4096

        /** Connects to a running guest. Throws IOException if there is none. */
        fun connect(hostSocket: File): GuestLink {
            val socket = LocalSocket(LocalSocket.SOCKET_SEQPACKET)
            try {
                socket.connect(LocalSocketAddress(hostSocket.path, LocalSocketAddress.Namespace.FILESYSTEM))
                val hello = ByteArray(16)
                val n = socket.inputStream.read(hello)
                val fds = socket.ancillaryFileDescriptors
                val h = ByteBuffer.wrap(hello).order(ByteOrder.LITTLE_ENDIAN)
                if (n != 16 || h.getInt(0) != MAGIC || fds == null || fds.isEmpty()) {
                    throw IOException("unexpected greeting from the supervisor")
                }
                val (w, hgt, smem) = Triple(h.getInt(4), h.getInt(8), h.getInt(12))
                if (w <= 0 || hgt <= 0 || smem < w * hgt * 4) throw IOException("bad display mode ${w}x$hgt")
                // The mapping outlives the descriptor.
                val map = FileInputStream(fds[0]).use {
                    it.channel.map(FileChannel.MapMode.READ_ONLY, 0, (smem + TRAILER_LEN).toLong())
                }
                map.order(ByteOrder.LITTLE_ENDIAN)
                return GuestLink(socket, map, w, hgt, smem)
            } catch (e: Exception) {
                socket.close()
                throw if (e is IOException) e else IOException(e)
            }
        }
    }

    private val sender = Executors.newSingleThreadExecutor()

    /** Page flips the guest has made so far (wraps). */
    fun frames(): Int = pixels.getInt(trailer + 4)

    /**
     * The guest's front screen: [width] x [height] pixels, 4 bytes each in
     * R, G, B, X order. A view of the shared memory, not a copy.
     */
    fun front(): ByteBuffer {
        val y = pixels.getInt(trailer).coerceIn(0, height)
        val b = pixels.duplicate()
        b.position(y * width * 4)
        b.limit(y * width * 4 + width * height * 4)
        return b
    }

    /** Sends one input report (from [InputEncoder]) to the guest. */
    fun send(report: ByteArray?) {
        if (report == null || sender.isShutdown) return
        sender.execute {
            try {
                socket.outputStream.write(report)
            } catch (e: IOException) {
                // The guest is gone; the display notices through its own checks.
                Log.w(Vm.TAG, "input not sent: $e")
            }
        }
    }

    /**
     * True once the supervisor has closed the connection: its guest has
     * ended (stopped, or restarted with a new supervisor). The supervisor
     * sends nothing after its greeting, so any event but none means that.
     */
    fun isClosed(): Boolean = try {
        val p = StructPollfd().apply {
            fd = socket.fileDescriptor
            events = OsConstants.POLLIN.toShort()
        }
        Os.poll(arrayOf(p), 0) > 0 && p.revents.toInt() and
            (OsConstants.POLLHUP or OsConstants.POLLERR or OsConstants.POLLIN) != 0
    } catch (_: Exception) {
        true
    }

    override fun close() {
        sender.shutdown()
        try {
            socket.close()
        } catch (_: IOException) {
        }
    }
}
