package org.nestbox.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** Card K8: the phone's own screen as a guest screen. */
class ScreenTest {
    @Test
    fun thePhonesScreenUpright() {
        assertEquals(Library.Screen(1080, 2400, 396), Library.Screen.like(1080, 2400, 396))
        // Measured lying sideways: still upright for the guest.
        assertEquals(Library.Screen(1080, 2400, 440), Library.Screen.like(2400, 1080, 440))
        // Odd sides are made even.
        assertEquals(Library.Screen(1080, 2340, 440), Library.Screen.like(1081, 2341, 440))
    }

    @Test
    fun notOfferedWhenTheGuestCannotHaveIt() {
        assertNull(Library.Screen.like(2160, 4800, 560)) // too tall
        assertNull(Library.Screen.like(1440, 3200, 700)) // too dense
        assertNull(Library.Screen.like(240, 320, 120)) // too small
    }
}
