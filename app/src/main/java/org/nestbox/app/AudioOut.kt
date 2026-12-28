package org.nestbox.app

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.net.LocalSocket
import android.net.LocalSocketAddress
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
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
 *
 * The sound takes the phone's audio focus like a phone app's, unless the
 * user chose to mix ([SoundFocus], audio.md section 4.1).
 */
object AudioOut {
    private const val TAG = "NestboxAudio"
    /** nb-abi devipc::audio::OUT_RATE: the guest's mixer rate. */
    private const val RATE = 48000
    private const val IDLE_MS = 500

    /** The track's buffer: at first, at most, and how much longer after each time it ran dry. */
    private const val BUFFER_MS = 50
    private const val BUFFER_MAX_MS = 100
    private const val BUFFER_STEP_MS = 10

    @Volatile
    private var worker: Thread? = null

    @Volatile
    private var socket: LocalSocket? = null

    /** Of the connection that plays; null: none, or it mixes. */
    @Volatile
    private var focus: SoundFocus? = null

    /** The user opened the guest's display: sound silenced for another app's may be heard again. */
    fun userReturned() {
        focus?.userReturned()
    }

    /**
     * Plays what the guest behind [audioSocket] sends, until [disconnect].
     * [mix]: beside other apps' sound, whatever they play.
     */
    @Synchronized
    fun connect(context: Context, audioSocket: File, mix: Boolean, logLevels: Boolean) {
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
                play(context.applicationContext, s, me, mix, logLevels)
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

    private fun frames(ms: Int) = RATE * ms / 1000

    /** [SoundFocus] on the phone's AudioManager, for [track]. */
    private fun focusFor(context: Context, track: AudioTrack, attributes: AudioAttributes): SoundFocus {
        val manager = context.getSystemService(AudioManager::class.java)
        lateinit var focus: SoundFocus
        val asked = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
            .setAudioAttributes(attributes)
            .setAcceptsDelayedFocusGain(true)
            .setOnAudioFocusChangeListener({ change ->
                Log.i(TAG, "audio focus: $change")
                focus.changed(
                    when (change) {
                        AudioManager.AUDIOFOCUS_GAIN -> SoundFocus.State.HELD
                        AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK -> SoundFocus.State.DUCKED
                        AudioManager.AUDIOFOCUS_LOSS_TRANSIENT -> SoundFocus.State.WAITING
                        else -> SoundFocus.State.LOST
                    },
                )
            }, Handler(Looper.getMainLooper()))
            // The guest's own sound is quietened here, with its track's volume.
            .setWillPauseWhenDucked(true)
            .build()
        focus = SoundFocus(
            request = {
                when (manager.requestAudioFocus(asked)) {
                    AudioManager.AUDIOFOCUS_REQUEST_GRANTED -> SoundFocus.Answer.GRANTED
                    AudioManager.AUDIOFOCUS_REQUEST_DELAYED -> SoundFocus.Answer.DELAYED
                    else -> SoundFocus.Answer.REFUSED
                }.also { Log.i(TAG, "audio focus asked for: $it") }
            },
            abandon = { manager.abandonAudioFocusRequest(asked) },
            volume = { v ->
                try {
                    track.setVolume(v)
                } catch (_: IllegalStateException) {
                    // Released meanwhile.
                }
            },
        )
        return focus
    }

    private fun play(context: Context, s: LocalSocket, me: Thread, mix: Boolean, logLevels: Boolean) {
        val minBuf = AudioTrack.getMinBufferSize(RATE, AudioFormat.CHANNEL_OUT_STEREO, AudioFormat.ENCODING_PCM_16BIT)
        val attributes = AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_MEDIA)
            .setContentType(AudioAttributes.CONTENT_TYPE_UNKNOWN)
            .build()
        val track = AudioTrack.Builder()
            .setAudioAttributes(attributes)
            .setAudioFormat(
                AudioFormat.Builder()
                    .setSampleRate(RATE)
                    .setChannelMask(AudioFormat.CHANNEL_OUT_STEREO)
                    .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                    .build(),
            )
            // Room for BUFFER_MAX_MS; how much of it is used, see below.
            .setBufferSizeInBytes(maxOf(minBuf, frames(BUFFER_MAX_MS) * 4))
            .setTransferMode(AudioTrack.MODE_STREAM)
            .setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY)
            .build()
        // Short, so that the guest's sound follows its picture; it grows on a
        // phone where that is not enough to ride out scheduling hiccups.
        // Without the phone's low-latency path minBuf is the least that works.
        val fast = track.performanceMode == AudioTrack.PERFORMANCE_MODE_LOW_LATENCY
        track.setBufferSizeInFrames(if (fast) frames(BUFFER_MS) else maxOf(minBuf / 4, frames(BUFFER_MS)))
        var underruns = 0
        Log.i(TAG, "connected to the guest's sound: ${track.bufferSizeInFrames * 1000 / RATE} ms, low latency: $fast")
        s.soTimeout = IDLE_MS
        val input = s.inputStream
        val buf = ByteArray(64 * 1024)
        val levels = Levels()
        var written = 0L
        val focus = if (mix) null else focusFor(context, track, attributes)
        this.focus = focus
        try {
            while (worker === me) {
                val waiting = if (logLevels) input.available() else 0
                val n = try {
                    input.read(buf)
                } catch (e: IOException) {
                    // A LocalSocket read timeout surfaces as EAGAIN ("Try
                    // again"), not as SocketTimeoutException.
                    if (e !is SocketTimeoutException && e.message != "Try again") throw e
                    if (track.playState == AudioTrack.PLAYSTATE_PLAYING) track.pause()
                    focus?.quiet(SystemClock.elapsedRealtime())
                    // The guest had nothing to play: no reason for a longer buffer.
                    underruns = track.underrunCount
                    continue
                }
                if (n <= 0) break
                focus?.played(SystemClock.elapsedRealtime(), SoundFocus.audible(buf, n))
                if (track.playState != AudioTrack.PLAYSTATE_PLAYING) track.play()
                var off = 0
                while (off < n) {
                    val w = track.write(buf, off, n - off)
                    if (w < 0) throw IOException("AudioTrack.write: $w")
                    off += w
                }
                written += n / 4
                if (track.underrunCount > underruns) {
                    underruns = track.underrunCount
                    val size = track.bufferSizeInFrames
                    if (size < track.bufferCapacityInFrames) {
                        track.setBufferSizeInFrames(size + frames(BUFFER_STEP_MS))
                        Log.i(TAG, "the sound ran dry: buffer now ${track.bufferSizeInFrames * 1000 / RATE} ms")
                    }
                }
                if (logLevels) {
                    val inTrack = (written - (track.playbackHeadPosition.toLong() and 0xffffffffL)).toInt()
                    levels.add(buf, n, waiting, inTrack)
                }
            }
        } finally {
            focus?.close()
            if (this.focus === focus) this.focus = null
            track.release()
        }
    }

    /**
     * Debug builds: once a second, how loud the guest's sound was and its
     * pitch from zero crossings, for tests that play a tone, and how much
     * sound waited at most: in the socket and in the track (its latency).
     */
    private class Levels {
        private var start = System.nanoTime()
        private var bytes = 0L
        private var peak = 0
        private var crossings = 0
        private var frames = 0L
        private var last = 0
        private var waited = 0
        private var inTrack = 0

        /** [waitingBytes]: in the socket before this read. [trackFrames]: written and not played yet. */
        fun add(buf: ByteArray, n: Int, waitingBytes: Int, trackFrames: Int) {
            waited = maxOf(waited, waitingBytes)
            inTrack = maxOf(inTrack, trackFrames)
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
                Log.d(TAG, "audio: ${bytes / 1024} KiB, peak $peak, about $hz Hz, waiting ${waited / 4 * 1000 / RATE} + ${inTrack * 1000 / RATE} ms")
                start = now
                bytes = 0
                peak = 0
                crossings = 0
                frames = 0
                waited = 0
                inTrack = 0
            }
        }
    }
}
