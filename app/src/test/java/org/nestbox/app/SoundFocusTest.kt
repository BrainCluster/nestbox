package org.nestbox.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.nestbox.app.SoundFocus.Answer
import org.nestbox.app.SoundFocus.State

class SoundFocusTest {
    private var answer = Answer.GRANTED
    private var requests = 0
    private var abandons = 0
    private var volume = 1f
    private val focus = SoundFocus({ requests++; answer }, { abandons++ }, { volume = it })

    /** Sound from [from] to [to] ms, a packet every 20 ms. */
    private fun sound(from: Long, to: Long, audible: Boolean = true) {
        for (t in from until to step 20) focus.played(t, audible)
    }

    @Test
    fun aClickOnlyMixes() {
        sound(0, 300)
        sound(300, 4000, audible = false)
        sound(4000, 5000)
        assertEquals(State.NONE, focus.state)
        assertEquals(0, requests)
    }

    @Test
    fun musicTakesTheFocusAndSilenceGivesItBack() {
        sound(0, 2000)
        assertEquals(State.HELD, focus.state)
        assertEquals(1, requests)
        // Silence that is played (a game's open track) counts as silence.
        sound(2000, 6000, audible = false)
        assertEquals(State.HELD, focus.state)
        sound(6000, 7100, audible = false)
        assertEquals(State.NONE, focus.state)
        assertEquals(1, abandons)
    }

    @Test
    fun quietWithoutPacketsGivesItBackToo() {
        sound(0, 2000)
        focus.quiet(3000)
        assertEquals(State.HELD, focus.state)
        focus.quiet(7000)
        assertEquals(State.NONE, focus.state)
    }

    @Test
    fun aCallMutesAndTheSoundComesBack() {
        sound(0, 2000)
        focus.changed(State.WAITING)
        assertEquals(0f, volume)
        sound(2000, 4000)
        assertEquals(1, requests)
        focus.changed(State.HELD)
        assertEquals(1f, volume)
        focus.changed(State.DUCKED)
        assertEquals(SoundFocus.DUCK, volume)
    }

    @Test
    fun duringACallTheRequestWaits() {
        answer = Answer.DELAYED
        sound(0, 2000)
        assertEquals(State.WAITING, focus.state)
        assertEquals(0f, volume)
        focus.changed(State.HELD)
        assertEquals(1f, volume)
    }

    @Test
    fun anotherAppsMusicStaysUntilTheUserIsBack() {
        sound(0, 2000)
        focus.changed(State.LOST)
        assertEquals(0f, volume)
        assertEquals(1, abandons)
        sound(2000, 4000)
        focus.quiet(10_000)
        sound(10_000, 14_000)
        assertEquals(State.LOST, focus.state)
        assertEquals(1, requests)
        focus.userReturned()
        assertEquals(1f, volume)
        sound(14_000, 14_100)
        assertEquals(State.HELD, focus.state)
        assertEquals(2, requests)
    }

    @Test
    fun aRefusalIsAskedAgainLaterAndMixes() {
        answer = Answer.REFUSED
        sound(0, 2000)
        assertEquals(1, requests)
        assertEquals(1f, volume)
        sound(2000, 5000)
        assertEquals(2, requests)
    }

    @Test
    fun lateNewsAfterGivingItBackIsIgnored() {
        sound(0, 2000)
        focus.quiet(8000)
        focus.changed(State.WAITING)
        assertEquals(State.NONE, focus.state)
        assertEquals(1f, volume)
        focus.close()
        assertEquals(1, abandons)
    }

    @Test
    fun audibleTellsSilenceFromSound() {
        assertFalse(SoundFocus.audible(ByteArray(4096), 4096))
        val quiet = ByteArray(8).also { it[2] = -3; it[3] = -1 }
        assertFalse(SoundFocus.audible(quiet, 8))
        val loud = ByteArray(8).also { it[4] = 0; it[5] = -4 }
        assertTrue(SoundFocus.audible(loud, 8))
        assertFalse(SoundFocus.audible(loud, 4))
    }
}
