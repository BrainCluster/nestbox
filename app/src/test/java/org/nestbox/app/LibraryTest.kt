package org.nestbox.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.nio.file.Files

class LibraryTest {
    @Test
    fun ids() {
        assertEquals("work-phone", Library.newId("Work phone", emptySet()))
        assertEquals("games-2", Library.newId("  Games!! 2 ", emptySet()))
        // Letters outside a-z separate words, like spaces.
        assertEquals("n-c-d", Library.newId("Ünïcødé ✓", emptySet()))
        assertEquals("vm", Library.newId("✓✓✓", emptySet()))
        assertEquals("main-2", Library.newId("Main", setOf("main")))
        assertEquals("main-3", Library.newId("main", setOf("main", "main-2")))
        val long = Library.newId("a".repeat(100), emptySet())
        assertTrue(long.length <= 32)
        // Every id is valid for container-layout.md: [a-z0-9][a-z0-9-]{0,31}.
        for (n in listOf("x", "-x-", "9 lives", "A B C", "a".repeat(40) + "-", "--")) {
            val id = Library.newId(n, setOf("x"))
            assertTrue("$n -> $id", Regex("[a-z0-9][a-z0-9-]{0,31}").matches(id))
        }
    }

    @Test
    fun treeBytesCountsFilesOnly() {
        val dir = Files.createTempDirectory("nb-lib").toFile()
        try {
            dir.resolve("a").mkdirs()
            dir.resolve("a/f1").writeBytes(ByteArray(100))
            dir.resolve("f2").writeBytes(ByteArray(23))
            assertEquals(123L, Library.treeBytes(dir))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun abisTellWhetherARomNeeds32Bit() {
        val mixed = org.json.JSONObject("""{"abis": ["arm64-v8a", "armeabi-v7a", "armeabi"]}""")
        val only64 = org.json.JSONObject("""{"abis": ["arm64-v8a"]}""")
        val none = org.json.JSONObject("{}")
        assertTrue(Library.needs32Bit(Library.abis(mixed)))
        assertEquals(listOf("arm64-v8a"), Library.abis(only64))
        assertTrue(!Library.needs32Bit(Library.abis(only64)))
        // Manifests without the field (development ROMs) are 64-bit.
        assertEquals(listOf("arm64-v8a"), Library.abis(none))
    }

    @Test
    fun aContainerWithoutAManifestIs64Bit() {
        val dir = Files.createTempDirectory("nb-lib").toFile()
        try {
            assertEquals(listOf("arm64-v8a"), Library.containerAbis(dir))
            dir.resolve("rom.json").writeText("""{"abis": ["arm64-v8a", "armeabi-v7a"]}""")
            assertTrue(Library.needs32Bit(Library.containerAbis(dir)))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun angleIsOnForOldContainersAndCanBeDisabledPerPhone() {
        val dir = Files.createTempDirectory("nb-lib-angle").toFile()
        try {
            val old = dir.resolve("old").apply { mkdir() }
            old.resolve("container.json").writeText("""{"settings":{"gpu":true}}""")
            val work = dir.resolve("work").apply { mkdir() }
            Library.updateContainer(work, "Work", Library.Settings(angle = false), Library.Screen.DEFAULT)
            assertEquals(false, Library.settings(work).angle)
            assertTrue(Library.settings(old).angle)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun soundTakesTheAudioFocusUnlessChosenOtherwise() {
        val dir = Files.createTempDirectory("nb-lib-sound").toFile()
        try {
            val old = dir.resolve("old").apply { mkdir() }
            old.resolve("container.json").writeText("""{"settings":{"gpu":true}}""")
            assertEquals(false, Library.settings(old).mixSound)
            val work = dir.resolve("work").apply { mkdir() }
            Library.updateContainer(work, "Work", Library.Settings(mixSound = true), Library.Screen.DEFAULT)
            assertTrue(Library.settings(work).mixSound)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun batteryDefaultsToHostAndKeepsOlderContainers() {
        val dir = Files.createTempDirectory("nb-lib-battery").toFile()
        try {
            // A container made before the setting existed: host, the phone's battery.
            val old = dir.resolve("old").apply { mkdir() }
            old.resolve("container.json").writeText("""{"settings":{"gpu":true}}""")
            val s0 = Library.settings(old)
            assertEquals("host", s0.battery)
            assertEquals(75, s0.batteryLevel)
            assertEquals(false, s0.batteryCharging)

            val work = dir.resolve("work").apply { mkdir() }
            Library.updateContainer(
                work, "Work",
                Library.Settings(battery = "simulated", batteryLevel = 42, batteryCharging = true),
                Library.Screen.DEFAULT,
            )
            val s = Library.settings(work)
            assertEquals("simulated", s.battery)
            assertEquals(42, s.batteryLevel)
            assertTrue(s.batteryCharging)
            // Changing another setting leaves the battery mode as it was.
            // (A fresh directory: on Windows renameTo does not replace a file.)
            val work2 = dir.resolve("work2").apply { mkdir() }
            Library.updateContainer(work2, "Work 2", s.copy(gpu = false), Library.Screen.DEFAULT)
            assertEquals("simulated", Library.settings(work2).battery)
            assertEquals(false, Library.settings(work2).gpu)

            val off = dir.resolve("off").apply { mkdir() }
            Library.updateContainer(off, "Off", Library.Settings(battery = "off"), Library.Screen.DEFAULT)
            assertEquals("off", Library.settings(off).battery)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun batteryModeValuesAreValidated() {
        val dir = Files.createTempDirectory("nb-lib-battery2").toFile()
        try {
            // An unknown mode reads as host; the charge stays within 0..100.
            dir.resolve("container.json").writeText("""{"settings":{"battery":"bogus","batteryLevel":150}}""")
            val s = Library.settings(dir)
            assertEquals("host", s.battery)
            assertEquals(100, s.batteryLevel)
            dir.resolve("container.json").writeText("""{"settings":{"battery":"simulated","batteryLevel":-3}}""")
            assertEquals(0, Library.settings(dir).batteryLevel)
            assertEquals(listOf("host", "simulated", "off"), Library.BATTERY_MODES)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun sensorsDefaultToHostAndReadOlderContainers() {
        val dir = Files.createTempDirectory("nb-lib-sensors").toFile()
        try {
            // A container made before the setting existed: the phone's sensors, as before.
            val old = dir.resolve("old").apply { mkdir() }
            old.resolve("container.json").writeText("""{"settings":{"gpu":true}}""")
            assertEquals("host", Library.settings(old).sensors)
            // Older true/false values: true -> host, false -> off.
            old.resolve("container.json").writeText("""{"settings":{"sensors":true}}""")
            assertEquals("host", Library.settings(old).sensors)
            old.resolve("container.json").writeText("""{"settings":{"sensors":false}}""")
            assertEquals("off", Library.settings(old).sensors)
            // An unknown value reads as host.
            old.resolve("container.json").writeText("""{"settings":{"sensors":"bogus"}}""")
            assertEquals("host", Library.settings(old).sensors)

            val work = dir.resolve("work").apply { mkdir() }
            Library.updateContainer(work, "Work", Library.Settings(sensors = "simulated"), Library.Screen.DEFAULT)
            assertEquals("simulated", Library.settings(work).sensors)
            assertEquals("off", Library.parseSensorsMode(false))
            assertEquals("host", Library.parseSensorsMode(true))
            assertEquals(listOf("host", "simulated", "off"), Library.SENSORS_MODES)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun gpsDefaultsToOffAndSimulatedPositionIsSaved() {
        val dir = Files.createTempDirectory("nb-lib-gps").toFile()
        try {
            // A container made before the setting existed: no position, as before.
            val old = dir.resolve("old").apply { mkdir() }
            old.resolve("container.json").writeText("""{"settings":{"gpu":true}}""")
            val s0 = Library.settings(old)
            assertEquals("off", s0.gps)
            assertEquals(39.9042, s0.gpsLat, 1e-9)
            assertEquals(116.4074, s0.gpsLng, 1e-9)
            assertEquals(43.5, s0.gpsAlt, 1e-9)

            val work = dir.resolve("work").apply { mkdir() }
            Library.updateContainer(
                work, "Work",
                Library.Settings(gps = "simulated", gpsLat = -33.8688, gpsLng = -151.2093, gpsAlt = 58.0),
                Library.Screen.DEFAULT,
            )
            val s = Library.settings(work)
            assertEquals("simulated", s.gps)
            assertEquals(-33.8688, s.gpsLat, 1e-9)
            assertEquals(-151.2093, s.gpsLng, 1e-9)
            assertEquals(58.0, s.gpsAlt, 1e-9)

            // Changing another setting leaves the GPS position as it was.
            val work2 = dir.resolve("work2").apply { mkdir() }
            Library.updateContainer(work2, "Work 2", s.copy(gpu = false), Library.Screen.DEFAULT)
            assertEquals("simulated", Library.settings(work2).gps)
            assertEquals(-33.8688, Library.settings(work2).gpsLat, 1e-9)

            val off = dir.resolve("off").apply { mkdir() }
            Library.updateContainer(off, "Off", Library.Settings(gps = "off"), Library.Screen.DEFAULT)
            assertEquals("off", Library.settings(off).gps)

            // Host mode: the phone's own location; no simulated position.
            val host = dir.resolve("host").apply { mkdir() }
            Library.updateContainer(host, "Host", Library.Settings(gps = "host"), Library.Screen.DEFAULT)
            assertEquals("host", Library.settings(host).gps)
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test
    fun gpsModeAndCoordinatesAreValidated() {
        val dir = Files.createTempDirectory("nb-lib-gps2").toFile()
        try {
            // Unknown modes read as off; true/false are not positions either.
            for (bad in listOf("\"bogus\"", "true", "false", "1", "null")) {
                dir.resolve("container.json").writeText("""{"settings":{"gps":$bad}}""")
                assertEquals(bad, "off", Library.settings(dir).gps)
            }
            // Coordinates out of range or not numbers read as the defaults.
            dir.resolve("container.json").writeText(
                """{"settings":{"gps":"simulated","gpsLat":91,"gpsLng":-181,"gpsAlt":20001}}""",
            )
            val s = Library.settings(dir)
            assertEquals("simulated", s.gps)
            assertEquals(39.9042, s.gpsLat, 1e-9)
            assertEquals(116.4074, s.gpsLng, 1e-9)
            assertEquals(43.5, s.gpsAlt, 1e-9)
            dir.resolve("container.json").writeText(
                """{"settings":{"gps":"simulated","gpsLat":"north","gpsLng":true}}""",
            )
            assertEquals(39.9042, Library.settings(dir).gpsLat, 1e-9)
            assertEquals(116.4074, Library.settings(dir).gpsLng, 1e-9)
            // The extremes are kept.
            dir.resolve("container.json").writeText(
                """{"settings":{"gps":"simulated","gpsLat":-90,"gpsLng":180,"gpsAlt":-1000}}""",
            )
            val e = Library.settings(dir)
            assertEquals(-90.0, e.gpsLat, 1e-9)
            assertEquals(180.0, e.gpsLng, 1e-9)
            assertEquals(-1000.0, e.gpsAlt, 1e-9)
            assertEquals(listOf("host", "simulated", "off"), Library.GPS_MODES)
        } finally {
            dir.deleteRecursively()
        }
    }
}
