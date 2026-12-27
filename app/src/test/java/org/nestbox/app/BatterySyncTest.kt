package org.nestbox.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** The battery's power supply files and the commands for the guest's BatteryService (container-layout.md section 2.3). */
class BatterySyncTest {
    @Test
    fun simulatedBatteryShowsTheChosenChargeAndChargingState() {
        val charging = BatterySync.simulatedFiles(level = 42, charging = true)
        assertEquals("1", charging["ac"]?.get("online"))
        assertEquals("0", charging["usb"]?.get("online"))
        val b = charging["battery"]!!
        assertEquals("Battery", b["type"])
        assertEquals("1", b["present"])
        assertEquals("42", b["capacity"])
        assertEquals("Charging", b["status"])
        assertEquals("Good", b["health"])

        val idle = BatterySync.simulatedFiles(level = 80, charging = false)["battery"]!!
        assertEquals("80", idle["capacity"])
        assertEquals("Not charging", idle["status"])

        // Charging may show 0..100; not charging never shows 0 (Android would shut down).
        assertEquals("0", BatterySync.simulatedFiles(level = -5, charging = true)["battery"]!!["capacity"])
        assertEquals("100", BatterySync.simulatedFiles(level = 250, charging = true)["battery"]!!["capacity"])
        assertEquals("1", BatterySync.simulatedFiles(level = 0, charging = false)["battery"]!!["capacity"])
        assertEquals("100", BatterySync.simulatedFiles(level = 250, charging = false)["battery"]!!["capacity"])
        assertEquals(1, BatterySync.simulatedCapacity(0, false))
        assertEquals(0, BatterySync.simulatedCapacity(0, true))
        assertEquals(44, BatterySync.simulatedCapacity(44, false))
    }

    @Test
    fun offMeansNoBatteryButStillOnMainsPower() {
        val off = BatterySync.offFiles()
        assertEquals("1", off["ac"]?.get("online"))
        assertEquals("0", off["usb"]?.get("online"))
        val b = off["battery"]!!
        assertEquals("Battery", b["type"])
        assertEquals("0", b["present"])
        assertEquals("0", b["capacity"])
    }

    // --- commands for the guest's BatteryService ---

    @Test
    fun hostSendsNothing() {
        // host follows healthd: no `set` may freeze BatteryService's updates.
        assertTrue(BatterySync.guestSetCommands(33, Library.Settings.BATTERY_HOST, 50, true).isEmpty())
        assertTrue(BatterySync.guestSetCommands(19, Library.Settings.BATTERY_HOST, 50, true).isEmpty())
    }

    @Test
    fun android13SimulatedUsesCmdBatteryAndNeverPassesThroughADeadBattery() {
        val c = BatterySync.guestSetCommands(33, Library.Settings.BATTERY_SIMULATED, 44, true)
        assertEquals(
            listOf(
                "cmd battery set level 44", "cmd battery set status 2", "cmd battery set present 1",
                "cmd battery set ac 1", "cmd battery set usb 0",
            ),
            c,
        )
        // Not charging is status 4 (Not charging), still on mains power.
        val idle = BatterySync.guestSetCommands(33, Library.Settings.BATTERY_SIMULATED, 44, false)
        assertTrue(idle.contains("cmd battery set status 4"))
        assertTrue(idle.contains("cmd battery set ac 1"))
        // Never present before the charge and status are set: present at 0% not charging shuts down.
        assertTrue(c.indexOf("cmd battery set level 44") < c.indexOf("cmd battery set present 1"))
        assertTrue(c.indexOf("cmd battery set status 2") < c.indexOf("cmd battery set present 1"))
        // 0% charging: the status first, then the level, present last.
        val zero = BatterySync.guestSetCommands(33, Library.Settings.BATTERY_SIMULATED, 0, true)
        assertEquals(
            listOf(
                "cmd battery set status 2", "cmd battery set level 0", "cmd battery set present 1",
                "cmd battery set ac 1", "cmd battery set usb 0",
            ),
            zero,
        )
    }

    @Test
    fun android13OffTakesTheBatteryAwayFirst() {
        val c = BatterySync.guestSetCommands(33, Library.Settings.BATTERY_OFF, 44, true)
        assertEquals(
            listOf(
                "cmd battery set present 0", "cmd battery set level 0", "cmd battery set status 1",
                "cmd battery set ac 1", "cmd battery set usb 0",
            ),
            c,
        )
        // The reset used to let healthd deliver readings again.
        assertEquals("cmd battery reset", BatterySync.guestResetCommand(33))
    }

    @Test
    fun android71UsesDumpsysBatteryWithoutPresent() {
        // Android 7.1 has `cmd battery` but cannot set `present` (it prints "Unknown set option").
        // Like 4.4 and 5.1 it uses `dumpsys battery set`, which never sends `present`.
        assertTrue(BatterySync.guestSetCommands(25, Library.Settings.BATTERY_OFF, 44, true).isEmpty())
        val c = BatterySync.guestSetCommands(25, Library.Settings.BATTERY_SIMULATED, 44, false)
        assertEquals(
            listOf(
                "dumpsys battery set ac 1", "dumpsys battery set usb 0",
                "dumpsys battery set status 4", "dumpsys battery set level 44",
            ),
            c,
        )
        assertTrue(c.none { it.contains("present") })
        assertEquals("dumpsys battery reset", BatterySync.guestResetCommand(25))
    }

    @Test
    fun android44And51UseDumpsysBatteryWithMainsPowerFirst() {
        // No `cmd` before Android 8.0: `dumpsys battery set`.
        val c = BatterySync.guestSetCommands(19, Library.Settings.BATTERY_SIMULATED, 44, true)
        assertEquals(
            listOf(
                "dumpsys battery set ac 1", "dumpsys battery set usb 0",
                "dumpsys battery set status 2", "dumpsys battery set level 44",
            ),
            c,
        )
        // Mains power first: these versions shut down at level 0 when not powered.
        assertEquals("dumpsys battery set ac 1", c.first())
        // Off cannot take the battery away before Android 8.0: leave the level alone.
        assertTrue(BatterySync.guestSetCommands(19, Library.Settings.BATTERY_OFF, 44, true).isEmpty())
        assertTrue(BatterySync.guestSetCommands(22, Library.Settings.BATTERY_OFF, 44, true).isEmpty())
        assertEquals("dumpsys battery reset", BatterySync.guestResetCommand(19))
        assertEquals("dumpsys battery reset", BatterySync.guestResetCommand(22))
    }

    @Test
    fun android8IsTheFirstWithCmdBatteryAndPresent() {
        // API 26: `cmd battery` and `present`.
        val c = BatterySync.guestSetCommands(26, Library.Settings.BATTERY_SIMULATED, 50, true)
        assertEquals(
            listOf(
                "cmd battery set level 50", "cmd battery set status 2", "cmd battery set present 1",
                "cmd battery set ac 1", "cmd battery set usb 0",
            ),
            c,
        )
        val off = BatterySync.guestSetCommands(26, Library.Settings.BATTERY_OFF, 50, true)
        assertEquals("cmd battery set present 0", off.first())
        // API 25 is the last without `cmd battery set present`.
        assertEquals("cmd battery reset", BatterySync.guestResetCommand(26))
    }
}
