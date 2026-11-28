package org.nestbox.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class UpdatesTest {
    private val release = """
        {"tag_name": "v0.2.0", "html_url": "https://github.com/BrainCluster/nestbox/releases/tag/v0.2.0",
         "assets": [
           {"name": "nestbox-0.2.0.apk", "browser_download_url": "https://x/nestbox-0.2.0.apk"},
           {"name": "nbox-7-1-arm64.nbrom", "browser_download_url": "https://x/nbox-7-1-arm64.nbrom"},
           {"name": "nbox-7-1-arm64.json", "browser_download_url": "https://x/nbox-7-1-arm64.json"}
         ]}
    """.trimIndent()
    private val manifest = """{"id": "nbox-7-1-arm64", "build": {"version": "2026.12.01"}}"""

    @Test
    fun versions() {
        assertTrue(Updates.newer("0.2.0", "0.1.0"))
        assertTrue(Updates.newer("0.10.0", "0.9.1"))
        assertTrue(Updates.newer("1.0", "0.99.99"))
        assertFalse(Updates.newer("0.1.0", "0.1.0"))
        assertFalse(Updates.newer("0.1", "0.1.0"))
        assertFalse(Updates.newer("0.1.0", "0.2.0"))
        assertTrue(Updates.newer("2026.12.01", "2026.11.27"))
        assertFalse(Updates.newer("2026.11.27", "2026.11.27"))
    }

    @Test
    fun aRelease() {
        val r = Updates.parseRelease(release)
        assertEquals("0.2.0", r.version)
        assertEquals("https://x/nbox-7-1-arm64.json", r.romManifestUrl)
        assertEquals("https://x/nbox-7-1-arm64.nbrom", r.romUrl)
        assertEquals("2026.12.01", Updates.romBuildVersion(manifest))
        assertNull(Updates.romBuildVersion("""{"id": "x"}"""))
    }

    @Test
    fun comparisons() {
        val r = Updates.parseRelease(release)
        // Older app, older ROM.
        Updates.compare(r, manifest, "0.1.0", "2026.11.27").let {
            assertTrue(it.appUpdate)
            assertTrue(it.romUpdate)
            assertEquals("2026.12.01", it.romVersion)
        }
        // Up to date.
        Updates.compare(r, manifest, "0.2.0", "2026.12.01").let {
            assertFalse(it.appUpdate)
            assertFalse(it.romUpdate)
        }
        // No ROM installed: the release's is offered.
        assertTrue(Updates.compare(r, manifest, "0.2.0", null).romUpdate)
        // The manifest could not be read: no ROM update claimed for an installed ROM.
        assertFalse(Updates.compare(r, null, "0.2.0", "2026.11.27").romUpdate)
        // A release without a ROM.
        val bare = r.copy(romManifestUrl = null, romUrl = null)
        assertFalse(Updates.compare(bare, null, "0.1.0", null).romUpdate)
    }
}
