package org.nestbox.app

import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * Builds Linux input reports for the guest's virtual touch screen
 * (multitouch protocol B) and keys. Pure: no Android classes, so it is
 * unit-tested on the build machine. The Rust twin is
 * runtime/nb-supervisor/src/inputenc.rs; docs/specs/display-input.md has
 * the wire format (8 bytes per event: type u16, code u16, value i32).
 */
class InputEncoder {
    companion object {
        const val EV_SYN = 0
        const val EV_KEY = 1
        const val EV_ABS = 3
        const val BTN_TOUCH = 0x14a
        const val ABS_MT_SLOT = 0x2f
        const val ABS_MT_TOUCH_MAJOR = 0x30
        const val ABS_MT_POSITION_X = 0x35
        const val ABS_MT_POSITION_Y = 0x36
        const val ABS_MT_TRACKING_ID = 0x39
        const val ABS_MT_PRESSURE = 0x3a

        const val KEY_BACK = 158
        const val KEY_HOME = 172
        const val KEY_APP_SWITCH = 580
        const val KEY_VOLUME_DOWN = 114
        const val KEY_VOLUME_UP = 115

        const val MAX_SLOTS = 10
    }

    /** One finger as the host reports it. */
    data class Pointer(val id: Int, val x: Int, val y: Int)

    private class Slot(var tracking: Int = -1, var x: Int = 0, var y: Int = 0)

    private val slots = Array(MAX_SLOTS) { Slot() }
    private var nextTracking = 1
    private val out = ArrayList<Int>()

    private fun ev(type: Int, code: Int, value: Int) {
        out.add(type); out.add(code); out.add(value)
    }

    private fun take(): ByteArray? {
        if (out.isEmpty()) return null
        ev(EV_SYN, 0, 0)
        val b = ByteBuffer.allocate(out.size / 3 * 8).order(ByteOrder.LITTLE_ENDIAN)
        var i = 0
        while (i < out.size) {
            b.putShort(out[i].toShort()); b.putShort(out[i + 1].toShort()); b.putInt(out[i + 2])
            i += 3
        }
        out.clear()
        return b.array()
    }

    private fun anyDown() = slots.any { it.tracking >= 0 }

    /**
     * The fingers now on the screen, in guest pixels. Returns the report
     * that takes the guest from the previous state to this one, or null if
     * nothing changed. Pointer ids at or above [MAX_SLOTS] are ignored.
     */
    fun touch(pointers: List<Pointer>): ByteArray? {
        val wasDown = anyDown()
        for ((i, s) in slots.withIndex()) {
            if (s.tracking >= 0 && pointers.none { it.id == i }) {
                ev(EV_ABS, ABS_MT_SLOT, i)
                ev(EV_ABS, ABS_MT_TRACKING_ID, -1)
                s.tracking = -1
            }
        }
        for (p in pointers) {
            if (p.id !in 0 until MAX_SLOTS) continue
            val s = slots[p.id]
            if (s.tracking < 0) {
                s.tracking = nextTracking
                nextTracking = if (nextTracking >= 65535) 1 else nextTracking + 1
                s.x = p.x; s.y = p.y
                ev(EV_ABS, ABS_MT_SLOT, p.id)
                ev(EV_ABS, ABS_MT_TRACKING_ID, s.tracking)
                ev(EV_ABS, ABS_MT_POSITION_X, p.x)
                ev(EV_ABS, ABS_MT_POSITION_Y, p.y)
                ev(EV_ABS, ABS_MT_TOUCH_MAJOR, 8)
                ev(EV_ABS, ABS_MT_PRESSURE, 128)
            } else if (s.x != p.x || s.y != p.y) {
                ev(EV_ABS, ABS_MT_SLOT, p.id)
                if (s.x != p.x) ev(EV_ABS, ABS_MT_POSITION_X, p.x)
                if (s.y != p.y) ev(EV_ABS, ABS_MT_POSITION_Y, p.y)
                s.x = p.x; s.y = p.y
            }
        }
        val isDown = anyDown()
        if (isDown != wasDown) ev(EV_KEY, BTN_TOUCH, if (isDown) 1 else 0)
        return take()
    }

    /** A key (Linux key code) goes down or up. */
    fun key(code: Int, down: Boolean): ByteArray {
        ev(EV_KEY, code, if (down) 1 else 0)
        return take()!!
    }
}
