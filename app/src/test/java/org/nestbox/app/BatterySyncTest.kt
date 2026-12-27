package org.nestbox.app

import org.junit.Assert.assertEquals
import org.junit.Test

/** The simulated and off battery's power supply files (container-layout.md section 2.3). */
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
}
