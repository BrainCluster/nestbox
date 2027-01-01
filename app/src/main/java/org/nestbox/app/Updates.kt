package org.nestbox.app

import android.content.Context
import androidx.annotation.StringRes
import org.json.JSONObject
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL

/**
 * Releases on GitHub (card R8, docs/specs/release.md section 5). The app
 * goes online by itself for one thing, the update check when it is opened,
 * which the user can turn off ([checksOnOpen]); everything else is asked
 * for: **Download ROM…** (whose address starts as the latest release's ROM)
 * and **Check for updates**. A check reads the latest release and the
 * manifests of the installed ROMs it carries. Nothing is sent but the
 * requests themselves.
 */
object Updates {
    const val REPO = "BrainCluster/nestbox"
    /** The ROM every release carries, under a name without a version. */
    const val ROM_ID = "nbox-7-1-arm64"
    const val ROM_URL = "https://github.com/$REPO/releases/latest/download/$ROM_ID.nbrom"
    private const val LATEST = "https://api.github.com/repos/$REPO/releases/latest"
    private const val PREFS = "updates"
    private const val PREF_TIME = "checked"
    private const val PREF_ROM = "rom."

    data class Release(
        /** The app's version, from the tag `v<version>`. */
        val version: String,
        /** The release's page, for the APK. */
        val page: String,
        /**
         * Where each ROM's manifest (`<id>.json`) is, by ROM id: the ROMs
         * whose package the release carries too.
         */
        val romManifests: Map<String, String> = emptyMap(),
        /** The app itself, if the release has it with its checksum. */
        val apk: Apk? = null,
    )

    /** A release's `nestbox-<version>.apk`; [sha256] in lower case. */
    data class Apk(val url: String, val size: Long, val sha256: String)

    sealed class Result {
        data class Found(
            val release: Release,
            val appUpdate: Boolean,
            /** The release's build of each installed ROM it carries, by ROM id. */
            val romBuilds: Map<String, String> = emptyMap(),
            /** Installed ROMs the release carries, whose build could not be read. */
            val unknownRoms: Set<String> = emptySet(),
        ) : Result()

        /** The project has published nothing yet. */
        data object NoRelease : Result()

        data class Failed(val reason: Reason) : Result()
    }

    /** Why a check failed: a fixed message, or text from the system. */
    sealed interface Reason {
        data class Text(val text: String) : Reason
        data class Resource(@StringRes val id: Int, val args: List<Any> = emptyList()) : Reason
    }

    /** GitHub's release JSON (`releases/latest`). */
    fun parseRelease(json: String): Release {
        val j = JSONObject(json)
        val tag = j.getString("tag_name")
        val list = j.optJSONArray("assets")
        val all = (0 until (list?.length() ?: 0)).map { list!!.getJSONObject(it) }
        val assets = all
            .associate { it.optString("name") to it.optString("browser_download_url") }
        val manifests = assets.filterKeys { it.endsWith(".json") }.mapKeys { it.key.removeSuffix(".json") }
            .filterKeys { "$it.nbrom" in assets }
        val version = tag.removePrefix("v")
        return Release(
            version, j.optString("html_url"), manifests,
            all.firstOrNull { it.optString("name") == "nestbox-$version.apk" }?.let(::parseApk),
        )
    }

    private fun parseApk(asset: JSONObject): Apk? {
        val url = asset.optString("browser_download_url")
        val sha = asset.optString("digest").removePrefix("sha256:").lowercase()
        val size = asset.optLong("size")
        val good = url.startsWith("https://github.com/$REPO/releases/") && size > 0 && Regex("[0-9a-f]{64}").matches(sha)
        return if (good) Apk(url, size, sha) else null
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

    /**
     * The installed [roms] a later build exists of, by id, with that build:
     * [builds] is what the last check found. Only those the importer would
     * replace (`rompkg::replaces`): signed by the project, with a build
     * version of their own.
     */
    fun romUpdates(roms: List<Library.Rom>, builds: Map<String, String>): Map<String, String> =
        roms.mapNotNull { r ->
            val latest = builds[r.id]
            val installed = r.buildVersion
            if (r.verified && latest != null && installed != null && newer(latest, installed)) r.id to latest else null
        }.toMap()

    /**
     * The check, with the network given: [get] returns the status code and
     * the body. [installedRoms]: ids; only their manifests are asked for.
     */
    fun check(appVersion: String, installedRoms: Set<String>, get: (String) -> Pair<Int, String> = ::get): Result = try {
        val (code, body) = get(LATEST)
        when (code) {
            200 -> {
                val r = parseRelease(body)
                val asked = r.romManifests.filterKeys { it in installedRoms }
                val builds = asked.mapNotNull { (id, url) ->
                    val (c, manifest) = get(url)
                    val build = if (c == 200) runCatching { romBuildVersion(manifest) }.getOrNull() else null
                    build?.let { id to it }
                }.toMap()
                Result.Found(r, newer(r.version, appVersion), builds, asked.keys - builds.keys)
            }
            404 -> Result.NoRelease
            else -> Result.Failed(Reason.Resource(R.string.updates_github_answered, listOf(code)))
        }
    } catch (e: IOException) {
        Result.Failed(Reason.Text(e.message ?: e.javaClass.simpleName))
    } catch (e: org.json.JSONException) {
        Result.Failed(Reason.Resource(R.string.updates_bad_answer))
    }

    /** What the last successful check found, kept so the Systems tab still shows it later. */
    data class RomCheck(
        val builds: Map<String, String> = emptyMap(),
        /** When, in milliseconds since 1970; 0: never. */
        val time: Long = 0,
    ) {
        /** With a later check's [found]; a build it could not read stays as known before. */
        fun with(found: Result.Found, now: Long) = RomCheck(builds + found.romBuilds, now)
    }

    fun loadRomCheck(context: Context): RomCheck {
        val p = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        val builds = p.all.mapNotNull { (k, v) ->
            if (k.startsWith(PREF_ROM) && v is String) k.removePrefix(PREF_ROM) to v else null
        }
        return RomCheck(builds.toMap(), p.getLong(PREF_TIME, 0))
    }

    fun saveRomCheck(context: Context, check: RomCheck) {
        val e = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().clear().putLong(PREF_TIME, check.time)
        check.builds.forEach { (id, build) -> e.putString(PREF_ROM + id, build) }
        e.apply()
    }

    /** Apart from [PREFS], which each check writes anew. */
    private const val SETTINGS = "update-settings"
    private const val PREF_ON_OPEN = "on-open"
    private const val PREF_TRIED = "tried"
    /** Opening the app again and again asks GitHub only once in this time. */
    const val ON_OPEN_MS = 15 * 60_000L

    private fun settings(context: Context) = context.getSharedPreferences(SETTINGS, Context.MODE_PRIVATE)

    /** **Check when Nestbox opens**, on unless the user turned it off. */
    fun checksOnOpen(context: Context): Boolean = settings(context).getBoolean(PREF_ON_OPEN, true)

    fun setChecksOnOpen(context: Context, on: Boolean) = settings(context).edit().putBoolean(PREF_ON_OPEN, on).apply()

    /** Whether to check now that the app opens; if so, notes the time. */
    fun dueOnOpen(context: Context, now: Long = System.currentTimeMillis()): Boolean {
        val p = settings(context)
        if (!p.getBoolean(PREF_ON_OPEN, true) || !due(p.getLong(PREF_TRIED, 0), now)) return false
        p.edit().putLong(PREF_TRIED, now).apply()
        return true
    }

    /** A clock that was set back does not stop the checks. */
    fun due(tried: Long, now: Long): Boolean = now - tried !in 0 until ON_OPEN_MS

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
