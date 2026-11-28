package org.nestbox.app

import org.json.JSONObject
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL

/**
 * Releases on GitHub (card R8, docs/specs/release.md section 5). The app
 * goes online only when the user asks: **Download ROM…** (whose address
 * starts as the latest release's ROM) and **Check for updates**, which
 * reads the latest release and its ROM's manifest. Nothing is sent but the
 * requests themselves; nothing is checked on its own.
 */
object Updates {
    const val REPO = "BrainCluster/nestbox"
    /** The ROM every release carries, under a name without a version. */
    const val ROM_ID = "nbox-7-1-arm64"
    const val ROM_URL = "https://github.com/$REPO/releases/latest/download/$ROM_ID.nbrom"
    private const val LATEST = "https://api.github.com/repos/$REPO/releases/latest"

    data class Release(
        /** The app's version, from the tag `v<version>`. */
        val version: String,
        /** The release's page, for the APK. */
        val page: String,
        /** Where the release's ROM manifest (`<ROM_ID>.json`) is, if it has one. */
        val romManifestUrl: String?,
        val romUrl: String?,
    )

    sealed class Result {
        data class Found(
            val release: Release,
            val appUpdate: Boolean,
            /** The release's ROM build, if known. */
            val romVersion: String?,
            /** Newer than the installed one, or none is installed. */
            val romUpdate: Boolean,
        ) : Result()

        /** The project has published nothing yet. */
        data object NoRelease : Result()

        data class Failed(val reason: String) : Result()
    }

    /** GitHub's release JSON (`releases/latest`). */
    fun parseRelease(json: String): Release {
        val j = JSONObject(json)
        val tag = j.getString("tag_name")
        val assets = j.optJSONArray("assets")
        var manifest: String? = null
        var rom: String? = null
        for (i in 0 until (assets?.length() ?: 0)) {
            val a = assets!!.getJSONObject(i)
            when (a.optString("name")) {
                "$ROM_ID.json" -> manifest = a.optString("browser_download_url")
                "$ROM_ID.nbrom" -> rom = a.optString("browser_download_url")
            }
        }
        return Release(tag.removePrefix("v"), j.optString("html_url"), manifest, rom)
    }

    /** `rom.json`'s `build.version`. */
    fun romBuildVersion(json: String): String? =
        JSONObject(json).optJSONObject("build")?.optString("version")?.takeIf { it.isNotEmpty() }

    /**
     * Whether version [a] is later than [b]: dotted numbers compared one by
     * one (`0.10.0` is later than `0.9.1`; ROM builds are `YYYY.MM.DD`).
     * Anything that is not a number counts as 0.
     */
    fun newer(a: String, b: String): Boolean {
        val x = a.split('.', '-').map { it.toIntOrNull() ?: 0 }
        val y = b.split('.', '-').map { it.toIntOrNull() ?: 0 }
        for (i in 0 until maxOf(x.size, y.size)) {
            val d = x.getOrElse(i) { 0 } - y.getOrElse(i) { 0 }
            if (d != 0) return d > 0
        }
        return false
    }

    /** The comparison, apart from the network. */
    fun compare(release: Release, romManifest: String?, appVersion: String, installedRom: String?): Result.Found {
        val romVersion = romManifest?.let { runCatching { romBuildVersion(it) }.getOrNull() }
        return Result.Found(
            release,
            appUpdate = newer(release.version, appVersion),
            romVersion = romVersion,
            romUpdate = release.romUrl != null &&
                (installedRom == null || (romVersion != null && newer(romVersion, installedRom))),
        )
    }

    /** Asks GitHub; blocks. [installedRom]: the installed [ROM_ID]'s build version. */
    fun check(appVersion: String, installedRom: String?): Result = try {
        val (code, body) = get(LATEST)
        when (code) {
            200 -> {
                val r = parseRelease(body)
                val manifest = r.romManifestUrl?.let { u -> get(u).takeIf { it.first == 200 }?.second }
                compare(r, manifest, appVersion, installedRom)
            }
            404 -> Result.NoRelease
            else -> Result.Failed("GitHub answered $code")
        }
    } catch (e: IOException) {
        Result.Failed(e.message ?: e.javaClass.simpleName)
    } catch (e: org.json.JSONException) {
        Result.Failed("GitHub's answer could not be read")
    }

    private fun get(url: String): Pair<Int, String> {
        val c = URL(url).openConnection() as HttpURLConnection
        c.connectTimeout = 15_000
        c.readTimeout = 20_000
        c.setRequestProperty("Accept", "application/vnd.github+json")
        try {
            val code = c.responseCode
            val body = if (code == 200) c.inputStream.use { it.readBytes().decodeToString() } else ""
            return code to body
        } finally {
            c.disconnect()
        }
    }
}
