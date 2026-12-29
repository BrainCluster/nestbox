package org.nestbox.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** The phone's frame times for the guest (display-input.md section 8.1). */
class HostVsyncTest {
    @Test
    fun theRealPeriodComesFromFramesFarApart() {
        val c = HostVsync.Clock()
        assertNull(c.frame(1_000_000_000, 60f))
        // A display that says 60 Hz and runs at 60.57.
        assertEquals(16_510_000L, c.frame(1_000_000_000 + 31 * 16_510_000L, 60f))
        // Another rate, then a pause: start again.
        assertNull(c.frame(2_000_000_000, 120f))
        assertEquals(8_333_333L, c.frame(2_000_000_000 + 60 * 8_333_333L, 120f))
        assertNull(c.frame(9_000_000_000, 120f))
        // Times that do not fit the rate are not believed.
        assertNull(c.frame(9_000_000_000 + 12_000_000, 120f))
    }

    @Test
    fun theGuestTicksOnWholePeriodsOfThePhone() {
        assertEquals(16_510_000L, HostVsync.guestPeriod(16_510_000))
        assertEquals(16_666_666L, HostVsync.guestPeriod(8_333_333))
        assertNull(HostVsync.guestPeriod(11_111_111)) // 90 Hz
        assertNull(HostVsync.guestPeriod(6_944_444)) // 144 Hz
        assertEquals(16_666_668L, HostVsync.guestPeriod(4_166_667)) // 240 Hz
    }

    @Test
    fun theRecordIsWhatTheRomReads() {
        val b = HostVsync.record(6, 5_000_000_000, 16_510_000)
        assertEquals(24, b.remaining())
        assertEquals("NBVS", String(ByteArray(4) { b.get(it) }))
        assertEquals(6, b.getInt(4))
        assertEquals(5_000_000_000, b.getLong(8))
        assertEquals(16_510_000L, b.getLong(16))
    }
}
