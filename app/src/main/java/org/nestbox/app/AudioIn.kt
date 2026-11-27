package org.nestbox.app

import android.annotation.SuppressLint
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.net.LocalSocket
import android.net.LocalSocketAddress
import android.os.SystemClock
import android.util.Log
import java.io.File
import java.io.IOException
import java.io.OutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.concurrent.thread
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.sin

/**
 * The guest's microphone (card R6, docs/specs/audio.md).
 *
 * Connects to the container's `mic` socket. When a guest app records, the
 * supervisor sends a start command with the stream's rate and channels;
 * this records from the phone's microphone in that format and sends raw
 * PCM (16-bit) until a stop command. Without the microphone (no permission,
 * or Android refuses to record) it sends silence in real time, so the
 * guest's recording keeps its clock.
 *
 * Debuggable builds can send a test tone instead ([toneHz]), and log the
 * level and pitch of what they send once a second (`NestboxAudio`).
 */
object AudioIn {
    private const val TAG = "NestboxAudio"

    /** nb-abi devipc::pcm::MicCommand. */
    private const val MIC_START = 1
    private const val CMD_BYTES = 12
    private const val PERIOD_MS = 20

    @Volatile
    private var worker: Thread? = null

    @Volatile
    private var socket: LocalSocket? = null

    /**
     * Serves the guest behind [micSocket] until [disconnect]. [useMic]: may
     * record from the phone's microphone; [toneHz] > 0: a test tone instead.
     */
    @Synchronized
    fun connect(micSocket: File, useMic: Boolean, toneHz: Int, logLevels: Boolean) {
        disconnect()
        worker = thread(name = "nb-mic") {
            val me = Thread.currentThread()
            var s: LocalSocket? = null
            while (worker === me && s == null) {
                val c = LocalSocket(LocalSocket.SOCKET_SEQPACKET)
                try {
                    c.connect(LocalSocketAddress(micSocket.path, LocalSocketAddress.Namespace.FILESYSTEM))
                    s = c
                } catch (_: IOException) {
                    c.close()
                    Thread.sleep(100)
                }
            }
            if (s == null) return@thread
            socket = s
            val source = when {
                toneHz > 0 -> "a $toneHz Hz test tone"
                useMic -> "the microphone"
                else -> "silence"
            }
            Log.i(TAG, "guest microphone connected: $source")
            try {
                serve(s, me, useMic, toneHz, logLevels)
            } catch (e: Exception) {
                if (worker === me) Log.w(TAG, "guest microphone stopped: $e")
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

    /** Waits for commands; records between a start and the next command. */
    private fun serve(s: LocalSocket, me: Thread, useMic: Boolean, toneHz: Int, logLevels: Boolean) {
        val input = s.inputStream
        val output = s.outputStream
        val cmd = ByteArray(64)
        var recorder: Thread? = null
        var stop: BooleanArray? = null
        try {
            while (worker === me) {
                val n = input.read(cmd)
                if (n <= 0) break
                // Any command ends the recording before it.
                stop?.set(0, true)
                recorder?.join()
                recorder = null
                if (n < CMD_BYTES) continue
                val b = ByteBuffer.wrap(cmd, 0, CMD_BYTES).order(ByteOrder.LITTLE_ENDIAN)
                if (b.int != MIC_START) continue
                val rate = b.int
                val channels = b.int
                if (rate !in 8000..48000 || channels !in 1..2) continue
                val flag = BooleanArray(1)
                stop = flag
                recorder = thread(name = "nb-mic-record") {
                    try {
                        record(output, flag, rate, channels, useMic, toneHz, logLevels)
                    } catch (e: IOException) {
                        if (!flag[0]) Log.w(TAG, "guest microphone: $e")
                    }
                }
            }
        } finally {
            stop?.set(0, true)
            recorder?.join()
        }
    }

    @SuppressLint("MissingPermission") // useMic is only true with the permission (VmService).
    private fun record(
        out: OutputStream,
        stop: BooleanArray,
        rate: Int,
        channels: Int,
        useMic: Boolean,
        toneHz: Int,
        logLevels: Boolean,
    ) {
        val frame = channels * 2
        val chunk = ByteArray(rate * PERIOD_MS / 1000 * frame)
        val levels = if (logLevels) Levels(rate, channels) else null
        val mic = if (useMic && toneHz <= 0) openRecorder(rate, channels, chunk.size) else null
        val from = when {
            mic != null -> "the microphone"
            toneHz > 0 -> "a test tone"
            else -> "silence"
        }
        Log.i(TAG, "guest records at $rate Hz, $channels channels, from $from")
        try {
            if (mic != null) {
                mic.startRecording()
                while (!stop[0]) {
                    var off = 0
                    while (off < chunk.size && !stop[0]) {
                        val r = mic.read(chunk, off, chunk.size - off)
                        if (r < 0) throw IOException("AudioRecord.read: $r")
                        off += r
                    }
                    if (off == 0) continue
                    out.write(chunk, 0, off)
                    levels?.add(chunk, off)
                }
                return
            }
            // A tone or silence, paced by the clock.
            val start = SystemClock.elapsedRealtimeNanos()
            var sent = 0L
            while (!stop[0]) {
                if (toneHz > 0) {
                    var i = 0
                    var t = sent
                    while (i < chunk.size) {
                        val v = (12000 * sin(2 * PI * toneHz * t / rate)).toInt()
                        for (c in 0 until channels) {
                            chunk[i++] = v.toByte()
                            chunk[i++] = (v shr 8).toByte()
                        }
                        t++
                    }
                }
                out.write(chunk)
                levels?.add(chunk, chunk.size)
                sent += chunk.size / frame
                val due = start + sent * 1_000_000_000L / rate
                val wait = (due - SystemClock.elapsedRealtimeNanos()) / 1_000_000
                if (wait > 0) Thread.sleep(wait)
            }
        } finally {
            mic?.release()
            Log.i(TAG, "guest recording ended")
        }
    }

    /** The phone's microphone in the guest's format, or null if Android refuses. */
    @SuppressLint("MissingPermission")
    private fun openRecorder(rate: Int, channels: Int, chunk: Int): AudioRecord? {
        val mask = if (channels == 2) AudioFormat.CHANNEL_IN_STEREO else AudioFormat.CHANNEL_IN_MONO
        val min = AudioRecord.getMinBufferSize(rate, mask, AudioFormat.ENCODING_PCM_16BIT)
        if (min <= 0) {
            Log.w(TAG, "the phone cannot record at $rate Hz, $channels channels")
            return null
        }
        return try {
            val r = AudioRecord(MediaRecorder.AudioSource.MIC, rate, mask, AudioFormat.ENCODING_PCM_16BIT, maxOf(min, chunk * 4))
            if (r.state == AudioRecord.STATE_INITIALIZED) {
                r
            } else {
                r.release()
                Log.w(TAG, "the microphone did not open")
                null
            }
        } catch (e: Exception) {
            Log.w(TAG, "the microphone did not open: $e")
            null
        }
    }

    /** Debug builds: level and pitch of the first channel, once a second. */
    private class Levels(private val rate: Int, private val channels: Int) {
        private var start = System.nanoTime()
        private var peak = 0
        private var crossings = 0
        private var frames = 0L
        private var last = 0

        fun add(buf: ByteArray, n: Int) {
            var i = 0
            while (i + 1 < n) {
                val v = (buf[i].toInt() and 0xff) or (buf[i + 1].toInt() shl 8)
                peak = maxOf(peak, abs(v))
                if ((v >= 0) != (last >= 0)) crossings++
                last = v
                frames++
                i += channels * 2
            }
            val now = System.nanoTime()
            if (now - start >= 1_000_000_000L) {
                val hz = if (frames > 0) crossings / 2 * rate / frames else 0
                Log.d(TAG, "mic: peak $peak, about $hz Hz")
                start = now
                peak = 0
                crossings = 0
                frames = 0
            }
        }
    }
}
