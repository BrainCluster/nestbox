package org.nestbox.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class RomCatalogTest {
    /** The ids in `nb.py`'s `RELEASE_EXTRA_ROMS`, which every release carries. */
    private fun releaseExtraRoms(): Set<String> {
        // Gradle runs unit tests in the module's folder.
        val nb = listOf(File("../tools/nb.py"), File("tools/nb.py")).first { it.exists() }.readText()
        val block = nb.substringAfter("RELEASE_EXTRA_ROMS = {").substringBefore("}")
        return Regex("\"([a-z0-9-]+)\":").findAll(block).map { it.groupValues[1] }.toSet()
    }

    @Test
    fun listsWhatEveryReleaseCarries() {
        val extra = releaseExtraRoms()
        assertTrue("no RELEASE_EXTRA_ROMS found", extra.isNotEmpty())
        assertEquals(extra + Updates.ROM_ID, RomCatalog.entries.map { it.id }.toSet())
    }

    @Test
    fun entries() {
        val e = RomCatalog.entries.first { it.id == "nbox-4-4-arm" }
        assertEquals("Android 4.4 KitKat", e.title)
        assertEquals("https://github.com/BrainCluster/nestbox/releases/latest/download/nbox-4-4-arm.nbrom", e.url)
        assertEquals("Android 13", RomCatalog.entries.first { it.id == "nbox-13-arm64" }.title)
        // Oldest first, one recommended.
        assertEquals(RomCatalog.entries.sortedBy { it.androidApi }, RomCatalog.entries)
        assertEquals(1, RomCatalog.entries.count { it.recommended })
    }
}
