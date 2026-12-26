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
}
