package org.nestbox.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class KeyMapTest {
    /** nb-abi devipc::input::KEYS and KEYBOARD: what the guest's device has. */
    private val guestKeys = setOf(114, 115, 116, 139, 158, 172, 580) +
        (1..88) + (96..111) + (125..126)

    @Test
    fun keyCodes() {
        assertEquals(30, KeyMap.forKeyCode(29)) // A
        assertEquals(44, KeyMap.forKeyCode(54)) // Z
        assertEquals(11, KeyMap.forKeyCode(7)) // 0
        assertEquals(10, KeyMap.forKeyCode(16)) // 9
        assertEquals(14, KeyMap.forKeyCode(67)) // DEL is Backspace
        assertEquals(29, KeyMap.forKeyCode(113)) // CTRL_LEFT
        assertEquals(158, KeyMap.forKeyCode(4)) // BACK
        assertNull(KeyMap.forKeyCode(77)) // AT: typed as Shift+2 instead
    }

    @Test
    fun everyKeyExistsOnTheGuestsDevice() {
        for (code in 0..300) {
            val k = KeyMap.forKeyCode(code) ?: continue
            assertTrue("key code $code -> $k", k in guestKeys)
        }
    }

    @Test
    fun printableAscii() {
        for (c in ' '..'~') {
            val k = KeyMap.forChar(c)
            assertNotNull("$c", k)
            assertTrue("$c", k!!.first in guestKeys)
        }
        assertEquals(3 to true, KeyMap.forChar('@'))
        assertEquals(50 to true, KeyMap.forChar('M'))
        assertNull(KeyMap.forChar('é'))
    }
}
