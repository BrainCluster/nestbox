package org.nestbox.app

/**
 * When the guest's sound takes the phone's audio focus, and what it does when
 * another app takes it (docs/specs/audio.md section 4.1). Decisions only:
 * [AudioOut] tells it what it plays and carries out what it asks for.
 *
 * The guest's sound counts as one app's on the phone. Which guest app plays
 * is not known here, so the sound itself decides: after [START_MS] of it the
 * focus is taken, and other apps' music pauses; a key click or a notification
 * is over before that and only mixes. After [QUIET_MS] of silence it is given
 * back.
 */
class SoundFocus(
    /** Asks the phone for the focus. */
    private val request: () -> Answer,
    /** Gives the focus (or a request still waiting for it) back. */
    private val abandon: () -> Unit,
    /** Sets how loud the guest's sound is played, 0 to 1. */
    private val volume: (Float) -> Unit,
) {
    enum class Answer { GRANTED, DELAYED, REFUSED }

    enum class State {
        /** Not held and not asked for: the sound mixes with the phone's. */
        NONE,
        HELD,
        /** Another app plays something short over it: quieter. */
        DUCKED,
        /** For now another's (a call): silent until Android gives it back. */
        WAITING,
        /** Another app's for good (the user started music there): silent until the user is back at the guest. */
        LOST,
    }

    var state = State.NONE
        private set

    /** The current run of sound and its last moment; -1: none. */
    private var since = -1L
    private var last = -1L
    private var retryAt = 0L

    /** [audible]: whether what is played at [now] (ms) is more than silence. */
    @Synchronized
    fun played(now: Long, audible: Boolean) {
        if (!audible) {
            quiet(now)
            return
        }
        if (last < 0 || now - last > GAP_MS) since = now
        last = now
        if (state == State.NONE && now - since >= START_MS && now >= retryAt) {
            when (request()) {
                Answer.GRANTED -> to(State.HELD)
                Answer.DELAYED -> to(State.WAITING)
                Answer.REFUSED -> retryAt = now + RETRY_MS
            }
        }
    }

    /** Nothing, or only silence, is played at [now] (ms). */
    @Synchronized
    fun quiet(now: Long) {
        if (last < 0 || now - last < QUIET_MS) return
        since = -1
        last = -1
        // LOST stays: a game's next sound must not stop the music the user
        // started meanwhile.
        if (state != State.NONE && state != State.LOST) {
            abandon()
            to(State.NONE)
        }
    }

    /** The phone's word on the focus, after it was asked for. */
    @Synchronized
    fun changed(to: State) {
        // Late news about a focus already given back.
        if (state == State.NONE || state == State.LOST) return
        if (to == State.LOST) abandon()
        to(to)
    }

    /** The user opened the guest's display: its sound may be heard again. */
    @Synchronized
    fun userReturned() {
        if (state == State.LOST) to(State.NONE)
    }

    /** The guest stopped. */
    @Synchronized
    fun close() {
        if (state != State.NONE && state != State.LOST) abandon()
        state = State.NONE
    }

    private fun to(s: State) {
        state = s
        volume(
            when (s) {
                State.NONE, State.HELD -> 1f
                State.DUCKED -> DUCK
                State.WAITING, State.LOST -> 0f
            },
        )
    }

    companion object {
        /** Sound this long is more than a click or a notification. */
        const val START_MS = 1500L
        /** Shorter gaps do not end a run of sound. */
        const val GAP_MS = 700L
        /** Silence this long gives the focus back. */
        const val QUIET_MS = 5000L
        const val RETRY_MS = 3000L
        const val DUCK = 0.2f

        /** Whether 16-bit little-endian PCM holds more than silence (or a mixer's dither). */
        fun audible(pcm: ByteArray, n: Int): Boolean {
            var i = 0
            while (i + 1 < n) {
                val v = (pcm[i].toInt() and 0xff) or (pcm[i + 1].toInt() shl 8)
                if (v > FLOOR || v < -FLOOR) return true
                i += 2
            }
            return false
        }

        private const val FLOOR = 32
    }
}
