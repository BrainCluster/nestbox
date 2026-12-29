package org.nestbox.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.nestbox.app.DeviceChecks.Id
import org.nestbox.app.DeviceChecks.Phantom
import org.nestbox.app.DeviceChecks.State

class DeviceChecksTest {
    companion object {
        /** The reference phone after its setup: everything passes. */
        val GOOD = DeviceChecks.Facts(
            abis = listOf("arm64-v8a", "armeabi-v7a", "armeabi"),
            pageSize = 4096,
            freeBytes = 80L shl 30,
            sdk = 37,
            phantom = Phantom(read = true, limit = Int.MAX_VALUE),
            batteryExempt = true,
        )
    }

    private fun state(f: DeviceChecks.Facts, id: Id) = DeviceChecks.evaluate(f).single { it.id == id }.state

    @Test
    fun goodPhonePassesEverything() {
        val checks = DeviceChecks.evaluate(GOOD)
        assertEquals(Id.entries.toList(), checks.map { it.id })
        assertTrue(checks.all { it.state == State.PASS })
        assertTrue(DeviceChecks.canRun(checks))
    }

    @Test
    fun abiAndPageSize() {
        assertEquals(State.FAIL, state(GOOD.copy(abis = listOf("x86_64")), Id.ABI))
        // 64-bit only is fine: 32-bit code runs translated (card Y7), and it says so.
        assertEquals(State.PASS, state(GOOD.copy(abis = listOf("arm64-v8a")), Id.ABI))
        val only64 = DeviceChecks.evaluate(GOOD.copy(abis = listOf("arm64-v8a"))).single { it.id == Id.ABI }
        assertEquals(R.string.check_abi_supported_64only, only64.detailRes)
        val both = DeviceChecks.evaluate(GOOD).single { it.id == Id.ABI }
        assertEquals(R.string.check_abi_supported_mixed, both.detailRes)
        assertEquals(State.FAIL, state(GOOD.copy(pageSize = 16384), Id.PAGE_SIZE))
        assertFalse(DeviceChecks.canRun(DeviceChecks.evaluate(GOOD.copy(pageSize = 16384))))
    }

    @Test
    fun freeSpace() {
        assertEquals(State.FAIL, state(GOOD.copy(freeBytes = 500L shl 20), Id.FREE_SPACE))
        assertEquals(State.WARN, state(GOOD.copy(freeBytes = 2L shl 30), Id.FREE_SPACE))
        assertEquals(State.PASS, state(GOOD.copy(freeBytes = 4L shl 30), Id.FREE_SPACE))
    }

    @Test
    fun phantomLimit() {
        assertEquals(State.UNKNOWN, state(GOOD.copy(phantom = Phantom(read = false)), Id.PHANTOM))
        // Unset means Android's default of 32.
        assertEquals(State.FAIL, state(GOOD.copy(phantom = Phantom(read = true)), Id.PHANTOM))
        assertEquals(State.FAIL, state(GOOD.copy(phantom = Phantom(read = true, limit = 64)), Id.PHANTOM))
        assertEquals(State.PASS, state(GOOD.copy(phantom = Phantom(read = true, limit = 256)), Id.PHANTOM))
        assertEquals(State.PASS, state(GOOD.copy(phantom = Phantom(read = true, limit = 32, monitorDisabled = true)), Id.PHANTOM))
        // Android 11 and older have no phantom-process killer.
        assertEquals(State.PASS, state(GOOD.copy(sdk = 30, phantom = Phantom(read = false)), Id.PHANTOM))
        val unknown = DeviceChecks.evaluate(GOOD.copy(phantom = Phantom(read = false)))
        assertTrue("unknown is no reason to refuse", DeviceChecks.canRun(unknown))
    }

    @Test
    fun phantomCommandsAndParsing() {
        assertEquals(2, DeviceChecks.phantomCommands(33).size)
        assertTrue(DeviceChecks.phantomCommands(34).last().contains("settings_enable_monitor_phantom_procs false"))
        assertEquals(Phantom(read = true, limit = 2147483647, monitorDisabled = false), DeviceChecks.parsePhantom("2147483647\nnull\n"))
        assertEquals(Phantom(read = true, limit = null, monitorDisabled = true), DeviceChecks.parsePhantom("null\nfalse\n"))
        assertFalse(DeviceChecks.parsePhantom("").read)
    }

    @Test
    fun battery() {
        val c = DeviceChecks.evaluate(GOOD.copy(batteryExempt = false)).single { it.id == Id.BATTERY }
        assertEquals(State.WARN, c.state)
        assertEquals(DeviceChecks.Fix.BATTERY_DIALOG, c.fix)
    }
}
