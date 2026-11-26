package org.nestbox.app

import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack
import android.net.LocalSocket
import android.net.LocalSocketAddress
import android.util.Log
import java.io.File
import java.io.IOException
import java.net.SocketTimeoutException
import kotlin.concurrent.thread
import kotlin.math.abs

/**
 * Plays the guest's sound (card X1, docs/specs/audio.md).
 *
 * The supervisor sends raw PCM on the container's `audio` socket: 48 kHz,
 * stereo, 16-bit. Writes to the [AudioTrack] block while its buffer is
 * full, and that back-pressure paces the guest's own mixer. The track is
 * paused after half a second without sound, so an idle guest holds no
 * audio session.
 */
object AudioOut {
    private const val TAG = "NestboxAudio"
    /** nb-abi devipc::audio::OUT_RATE: the guest's mixer rate. */
    private const val RATE = 48000
    private const val IDLE_MS = 500

    @Volatile
    private var worker: Thread? = null

    @Volatile
    private var socket: LocalSocket? = null

    /** Plays what the guest behind [audioSocket] sends, until [disconnect]. */
    @Synchronized
    fun connect(audioSocket: File, logLevels: Boolean) {
        disconnect()
        worker = thread(name = "nb-audio") {
            val me = Thread.currentThread()
            var s: LocalSocket? = null
            while (worker === me && s == null) {
                val c = LocalSocket(LocalSocket.SOCKET_SEQPACKET)
                try {
                    c.connect(LocalSocketAddress(audioSocket.path, LocalSocketAddress.Namespace.FILESYSTEM))
                    s = c
                } catch (_: IOException) {
                    c.close()
                    Thread.sleep(100)
                }
            }
            if (s == null) return@thread
            socket = s
            try {
                play(s, me, logLevels)
            } catch (e: Exception) {
                if (worker === me) Log.w(TAG, "audio stopped: $e")
            } finally {
                try {
                    s.close()
                } catch (_: IOException) {
                }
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

    private fun play(s: LocalSocket, me: Thread, logLevels: Boolean) {
        val minBuf = AudioTrack.getMinBufferSize(RATE, AudioFormat.CHANNEL_OUT_STEREO, AudioFormat.ENCODING_PCM_16BIT)
        val track = AudioTrack.Builder()
            .setAudioAttributes(
                AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_UNKNOWN)
                    .build(),
            )
            .setAudioFormat(
                AudioFormat.Builder()
                    .setSampleRate(RATE)
                    .setChannelMask(AudioFormat.CHANNEL_OUT_STEREO)
                    .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                    .build(),
            )
            // About 100 ms: enough to ride out scheduling hiccups, short
            // enough that the guest's sound follows its picture.
            .setBufferSizeInBytes(maxOf(minBuf, RATE * 4 / 10))
            .setTransferMode(AudioTrack.MODE_STREAM)
            .build()
        Log.i(TAG, "connected to the guest's sound")
        s.soTimeout = IDLE_MS
        val input = s.inputStream
        val buf = ByteArray(64 * 1024)
        val levels = Levels()
        try {
            while (worker === me) {
                val n = try {
                    input.read(buf)
                } catch (e: IOException) {
                    // A LocalSocket read timeout surfaces as EAGAIN ("Try
                    // again"), not as SocketTimeoutException.
                    if (e !is SocketTimeoutException && e.message != "Try again") throw e
                    if (track.playState == AudioTrack.PLAYSTATE_PLAYING) track.pause()
                    continue
                }
                if (n <= 0) break
                if (track.playState != AudioTrack.PLAYSTATE_PLAYING) track.play()
                var off = 0
                while (off < n) {
                    val w = track.write(buf, off, n - off)
                    if (w < 0) throw IOException("AudioTrack.write: $w")
                    off += w
                }
                if (logLevels) levels.add(buf, n)
            }
        } finally {
            track.release()
        }
    }

    /**
     * Debug builds: once a second, how loud the guest's sound was and its
     * pitch from zero crossings, for tests that play a tone.
     */
    private class Levels {
        private var start = System.nanoTime()
        private var bytes = 0L
        private var peak = 0
        private var crossings = 0
        private var frames = 0L
        private var last = 0

        fun add(buf: ByteArray, n: Int) {
            var i = 0
            // Left channel of each 4-byte frame.
            while (i + 3 < n) {
                val v = (buf[i].toInt() and 0xff) or (buf[i + 1].toInt() shl 8)
                peak = maxOf(peak, abs(v))
                if ((v >= 0) != (last >= 0)) crossings++
                last = v
                frames++
                i += 4
            }
            bytes += n
            val now = System.nanoTime()
            if (now - start >= 1_000_000_000L) {
                val hz = if (frames > 0) crossings / 2 * RATE / frames else 0
                Log.d(TAG, "audio: ${bytes / 1024} KiB, peak $peak, about $hz Hz")
                start = now
                bytes = 0
                peak = 0
                crossings = 0
                frames = 0
            }
        }
    }
}
