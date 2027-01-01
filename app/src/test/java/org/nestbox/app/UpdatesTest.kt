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
           {"name": "nbox-7-1-arm64.json", "browser_download_url": "https://x/nbox-7-1-arm64.json"},
           {"name": "nbox-9-arm64.nbrom", "browser_download_url": "https://x/nbox-9-arm64.nbrom"},
           {"name": "nbox-9-arm64.json", "browser_download_url": "https://x/nbox-9-arm64.json"},
           {"name": "other.json", "browser_download_url": "https://x/other.json"}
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
        // A manifest without its package is no ROM.
        assertEquals(
            mapOf("nbox-7-1-arm64" to "https://x/nbox-7-1-arm64.json", "nbox-9-arm64" to "https://x/nbox-9-arm64.json"),
            r.romManifests,
        )
        assertEquals("2026.12.01", Updates.romBuildVersion(manifest))
        assertNull(Updates.romBuildVersion("""{"id": "x"}"""))
    }

    @Test
    fun theReleasesApk() {
        val sha = "ab".repeat(32)
        val good = "https://github.com/BrainCluster/nestbox/releases/download/v0.2.0/nestbox-0.2.0.apk"
        fun apk(name: String = "nestbox-0.2.0.apk", url: String = good, digest: String = "sha256:$sha", size: Long = 5) =
            Updates.parseRelease(
                """{"tag_name": "v0.2.0", "assets": [{"name": "$name", "browser_download_url": "$url", "digest": "$digest", "size": $size}]}""",
            ).apk
        assertEquals(Updates.Apk(good, 5, sha), apk())
        assertNull(apk(name = "nestbox-0.2.0-unsigned.apk"))
        assertNull(apk(url = "https://example.org/nestbox-0.2.0.apk"))
        assertNull(apk(digest = "null"))
        assertNull(apk(size = 0))
        assertNull(Updates.parseRelease(release).apk)
    }

    @Test
    fun checksWhenOpened() {
        val now = 1_800_000_000_000
        assertTrue(Updates.due(0, now))
        assertFalse(Updates.due(now - 1000, now))
        assertTrue(Updates.due(now - Updates.ON_OPEN_MS, now))
        assertTrue(Updates.due(now + 1000, now))
    }

    @Test
    fun whatCanReplaceTheApp() {
        val own = AppUpdate.Identity("org.nestbox.app", 702, setOf("key"))
        assertNull(AppUpdate.wrong(own, own.copy(version = 703)))
        assertEquals(R.string.app_update_not_newer, AppUpdate.wrong(own, own))
        assertEquals(R.string.app_update_other_key, AppUpdate.wrong(own, own.copy(version = 703, signers = setOf("other"))))
        assertEquals(R.string.app_update_other_app, AppUpdate.wrong(own, own.copy(packageName = "x", version = 703)))
    }

    private fun rom(id: String, build: String?, verified: Boolean = true) =
        Library.Rom(id, id, 25, verified = verified, bytes = 1, buildVersion = build)

    /** A check against [answers]; anything else is 404. Returns it and the addresses asked. */
    private fun check(app: String, roms: Set<String>, answers: Map<String, String>): Pair<Updates.Result, List<String>> {
        val asked = ArrayList<String>()
        val r = Updates.check(app, roms) { url ->
            asked += url
            answers[url]?.let { 200 to it } ?: (404 to "")
        }
        return r to asked
    }

    private val latest = "https://api.github.com/repos/BrainCluster/nestbox/releases/latest"

    @Test
    fun aCheck() {
        val answers = mapOf(latest to release, "https://x/nbox-7-1-arm64.json" to manifest)
        // Only installed ROMs' manifests are asked for; one of another origin is ignored.
        val (r, asked) = check("0.1.0", setOf("nbox-7-1-arm64", "my-own"), answers)
        r as Updates.Result.Found
        assertTrue(r.appUpdate)
        assertEquals(mapOf("nbox-7-1-arm64" to "2026.12.01"), r.romBuilds)
        assertEquals(emptySet<String>(), r.unknownRoms)
        assertEquals(listOf(latest, "https://x/nbox-7-1-arm64.json"), asked)

        // A manifest that cannot be read is said to be unknown, and a build known before stays.
        val (u, _) = check("0.2.0", setOf("nbox-7-1-arm64", "nbox-9-arm64"), answers)
        u as Updates.Result.Found
        assertFalse(u.appUpdate)
        assertEquals(setOf("nbox-9-arm64"), u.unknownRoms)
        val before = Updates.RomCheck(mapOf("nbox-7-1-arm64" to "2026.11.27", "nbox-9-arm64" to "2026.12.02"), 1)
        assertEquals(
            Updates.RomCheck(mapOf("nbox-7-1-arm64" to "2026.12.01", "nbox-9-arm64" to "2026.12.02"), 5),
            before.with(u, 5),
        )

        assertEquals(Updates.Result.NoRelease, check("0.1.0", emptySet(), emptyMap()).first)
        assertTrue(check("0.1.0", emptySet(), mapOf(latest to "<html>")).first is Updates.Result.Failed)
        assertTrue(Updates.check("0.1.0", emptySet()) { throw java.io.IOException("offline") } is Updates.Result.Failed)
    }

    @Test
    fun romUpdates() {
        val builds = mapOf("a" to "2026.12.25.2134")
        fun updates(r: Library.Rom) = Updates.romUpdates(listOf(r), builds)
        assertEquals(builds, updates(rom("a", "2026.12.07.1000")))
        assertEquals(builds, updates(rom("a", "2026.12.25")))
        // The same build, a later one, one without a version.
        assertEquals(emptyMap<String, String>(), updates(rom("a", "2026.12.25.2134")))
        assertEquals(emptyMap<String, String>(), updates(rom("a", "2026.12.26")))
        assertEquals(emptyMap<String, String>(), updates(rom("a", null)))
        // The importer never replaces an unsigned one; others were not checked.
        assertEquals(emptyMap<String, String>(), updates(rom("a", "2026.12.07", verified = false)))
        assertEquals(emptyMap<String, String>(), updates(rom("b", "2026.12.07")))
    }
}
