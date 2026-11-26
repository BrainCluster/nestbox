package org.nestbox.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import java.nio.ByteBuffer
import java.nio.ByteOrder

class InputEncoderTest {
    private fun events(report: ByteArray?): List<Triple<Int, Int, Int>> {
        val b = ByteBuffer.wrap(report!!).order(ByteOrder.LITTLE_ENDIAN)
        val out = ArrayList<Triple<Int, Int, Int>>()
        while (b.remaining() >= 8) {
            out.add(Triple(b.short.toInt() and 0xffff, b.short.toInt() and 0xffff, b.int))
        }
        return out
    }

    private fun p(id: Int, x: Int, y: Int) = InputEncoder.Pointer(id, x, y)

    @Test
    fun tapIsOneContact() {
        val e = InputEncoder()
        assertEquals(
            listOf(
                Triple(3, 0x2f, 0), Triple(3, 0x39, 1), Triple(3, 0x35, 100), Triple(3, 0x36, 200),
                Triple(3, 0x30, 8), Triple(3, 0x3a, 128), Triple(1, 0x14a, 1), Triple(0, 0, 0),
            ),
            events(e.touch(listOf(p(0, 100, 200)))),
        )
        assertEquals(
            listOf(Triple(3, 0x2f, 0), Triple(3, 0x39, -1), Triple(1, 0x14a, 0), Triple(0, 0, 0)),
            events(e.touch(emptyList())),
        )
    }

    @Test
    fun unchangedStateSendsNothing() {
        val e = InputEncoder()
        e.touch(listOf(p(0, 1, 2)))
        assertNull(e.touch(listOf(p(0, 1, 2))))
        assertNull(InputEncoder().touch(emptyList()))
    }

    @Test
    fun moveSendsOnlyChangedAxes() {
        val e = InputEncoder()
        e.touch(listOf(p(0, 10, 20)))
        assertEquals(
            listOf(Triple(3, 0x2f, 0), Triple(3, 0x36, 25), Triple(0, 0, 0)),
            events(e.touch(listOf(p(0, 10, 25)))),
        )
    }

    @Test
    fun secondFingerKeepsBtnTouch() {
        val e = InputEncoder()
        e.touch(listOf(p(0, 10, 20)))
        val down = events(e.touch(listOf(p(0, 10, 20), p(1, 30, 40))))
        assertEquals(Triple(3, 0x2f, 1), down[0])
        assertEquals(Triple(3, 0x39, 2), down[1])
        assertEquals(false, down.any { it.first == 1 })
        // The first finger lifts; the second stays.
        assertEquals(
            listOf(Triple(3, 0x2f, 0), Triple(3, 0x39, -1), Triple(0, 0, 0)),
            events(e.touch(listOf(p(1, 30, 40)))),
        )
        assertEquals(
            listOf(Triple(3, 0x2f, 1), Triple(3, 0x39, -1), Triple(1, 0x14a, 0), Triple(0, 0, 0)),
            events(e.touch(emptyList())),
        )
    }

    @Test
    fun keys() {
        val e = InputEncoder()
        assertEquals(listOf(Triple(1, 158, 1), Triple(0, 0, 0)), events(e.key(InputEncoder.KEY_BACK, true)))
        assertEquals(listOf(Triple(1, 580, 0), Triple(0, 0, 0)), events(e.key(InputEncoder.KEY_APP_SWITCH, false)))
    }
}
