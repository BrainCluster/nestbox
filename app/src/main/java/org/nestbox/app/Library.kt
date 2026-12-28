package org.nestbox.app

import org.json.JSONObject
import java.io.File
import java.nio.file.FileVisitResult
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.SimpleFileVisitor
import java.nio.file.attribute.BasicFileAttributes

/**
 * The ROMs and containers in the app's data (cards K4, K5,
 * docs/specs/container-layout.md section 1). The `:vm` process's jobs
 * ([VmJobs]) create and delete them; the UI changes only a container's
 * name and settings ([updateContainer]).
 */
object Library {
    data class Rom(
        val id: String,
        val name: String,
        val androidApi: Int,
        /** Signed by the project key; false: the user accepted it unsigned. */
        val verified: Boolean,
        val bytes: Long,
        /** `build.version` (`YYYY.MM.DD`) of Nestbox's own ROMs; null for others. */
        val buildVersion: String? = null,
        /** The manifest's `abis`: the code the ROM contains. */
        val abis: List<String> = listOf(ARM64),
    ) {
        /** Has 32-bit programs, which a 64-bit-only phone runs only translated (`nb-a32`). */
        val needs32Bit: Boolean get() = needs32Bit(abis)
    }

    const val ARM64 = "arm64-v8a"

    /** A ROM with [abis] (its manifest's) has 32-bit code. */
    fun needs32Bit(abis: List<String>) = abis.any { it != ARM64 }

    /** The manifest's `abis`, or arm64 alone where it has none. */
    fun abis(manifest: JSONObject): List<String> {
        val a = manifest.optJSONArray("abis") ?: return listOf(ARM64)
        return (0 until a.length()).map { a.getString(it) }.ifEmpty { listOf(ARM64) }
    }

    /**
     * The ABIs of the ROM container [dir] was made from (its copy of the
     * ROM's manifest, card E0); arm64 alone for a container without one.
     */
    fun containerAbis(dir: File): List<String> = try {
        abis(JSONObject(File(dir, "rom.json").readText()))
    } catch (_: Exception) {
        listOf(ARM64)
    }

    /** The message for a ROM with 32-bit code on a phone without 32-bit support. */
    const val NO_32_BIT =
        "Needs 32-bit support, which this phone does not have: virtual phones made from it cannot start."

    /** The note for a ROM with 32-bit code on a phone that runs it translated. */
    const val TRANSLATED_32_BIT =
        "Has 32-bit code, which this phone runs translated: virtual phones made from it are slower."

    data class Container(
        val id: String,
        val name: String,
        /** The ROM it was made from; null for one made by `nb.py guest setup`. */
        val romId: String?,
        val created: Long,
        val settings: Settings = Settings(),
        val screen: Screen = Screen.DEFAULT,
        /** Its ROM has 32-bit code ([Rom.needs32Bit]). */
        val needs32Bit: Boolean = false,
        /** Its system's Android API level; 0 if unknown. */
        val androidApi: Int = 0,
    )

    /** The API level of a container's system: its `rom.json`, else its build.prop. */
    fun containerApi(dir: File): Int {
        try {
            JSONObject(File(dir, "rom.json").readText()).optInt("android_api").takeIf { it > 0 }?.let { return it }
        } catch (_: Exception) {
        }
        return try {
            File(dir, "root/system/build.prop").useLines { lines ->
                lines.firstOrNull { it.startsWith("ro.build.version.sdk=") }
                    ?.substringAfter('=')?.trim()?.toIntOrNull() ?: 0
            }
        } catch (_: Exception) {
            0
        }
    }

    /** The Android version an API level is: "5.1" for 22; null if unknown. */
    fun androidVersion(api: Int): String? = when (api) {
        14, 15 -> "4.0"
        16 -> "4.1"
        17 -> "4.2"
        18 -> "4.3"
        19, 20 -> "4.4"
        21 -> "5.0"
        22 -> "5.1"
        23 -> "6.0"
        24 -> "7.0"
        25 -> "7.1"
        26 -> "8.0"
        27 -> "8.1"
        28 -> "9"
        32 -> "12L"
        in 29..31 -> (api - 19).toString()
        in 33..40 -> (api - 20).toString()
        else -> null
    }

    /**
     * The virtual phone's screen (card K8): `display` in `container.json`,
     * passed to the supervisor as `--display WxH@DPI` at every start. The
     * limits are `nb_abi::devipc::Display`'s.
     */
    data class Screen(val width: Int, val height: Int, val dpi: Int) {
        val isValid: Boolean
            get() = width in 320..4096 && height in 320..4096 && width % 2 == 0 && height % 2 == 0 && dpi in 120..640

        /** The `--display` argument. */
        val arg: String get() = "${width}x$height@$dpi"

        val label: String get() = "$width × $height, $dpi dpi"

        companion object {
            /** The only mode before card K8. */
            val DEFAULT = Screen(720, 1280, 320)

            /** What the screens offer: phone-like sizes, smallest (fastest in software) first. */
            val PRESETS = listOf(
                DEFAULT,
                Screen(1080, 1920, 420),
                Screen(1080, 2340, 440),
                Screen(1440, 2560, 560),
            )

            /**
             * A screen like this phone's, upright, for a phone of
             * [width] x [height] pixels at [dpi] (the density in use, so
             * the user's display size setting counts): odd sides are made
             * even. Null if the guest cannot have it (outside the limits).
             */
            fun like(width: Int, height: Int, dpi: Int): Screen? {
                val s = Screen(minOf(width, height) and 1.inv(), maxOf(width, height) and 1.inv(), dpi)
                return s.takeIf { it.isValid }
            }

            /** [like] this phone's screen. */
            fun host(context: android.content.Context): Screen? {
                val bounds = context.getSystemService(android.view.WindowManager::class.java)
                    .maximumWindowMetrics.bounds
                return like(bounds.width(), bounds.height(), context.resources.displayMetrics.densityDpi)
            }
        }
    }

    /**
     * Per virtual phone, chosen by the user (card K7); `settings` in
     * `container.json`. They take effect at the next start.
     */
    data class Settings(
        /** Render with the phone's GPU; false: in software (slower, for phones whose GPU fails). */
        val gpu: Boolean = true,
        /** Share the clipboard with the phone (clipboard-keyboard.md). */
        val clipboard: Boolean = true,
        /**
         * The guest records from the phone's microphone (audio.md); needs the
         * app's microphone permission. Off: the guest records silence.
         */
        val microphone: Boolean = false,
        /**
         * The guest's sound plays beside other apps' (audio.md section 4.1).
         * Off: like a phone app's, it pauses their music, and is silent
         * during calls and when the user starts music elsewhere.
         */
        val mixSound: Boolean = false,
        /**
         * The guest's motion sensors (accelerometer, gyroscope and compass;
         * sensors.md): [SENSORS_HOST] reads this phone's while the display is
         * shown, [SENSORS_SIMULATED] sends fixed readings without touching
         * the phone's sensors, [SENSORS_OFF] gives the guest none. Unknown
         * values read as host.
         */
        val sensors: String = SENSORS_HOST,
        /**
         * Apps in the guest may use `su` (card R7, rom-build.md section 7).
         * Only Nestbox's own ROM has a `su` that apps can use; off, it is
         * hidden. Root in the guest is not root on the phone.
         */
        val rootForApps: Boolean = false,
        /**
         * Name lookups of ad servers fail at once (network.md section 3.1):
         * old games wait for their ad libraries' dead servers otherwise.
         */
        val blockAds: Boolean = true,
        /**
         * Run the system's 32-bit programs under `nb-a32` even on a phone
         * that runs them itself (arm32-translation.md section 3.8): slower,
         * for phones whose 32-bit support is broken. 64-bit-only phones
         * always translate.
         */
        val translate32: Boolean = false,
        /**
         * On a Mali GPU, Android 12 and later: draw through ANGLE (on Vulkan)
         * instead of the phone's OpenGL ES driver, which draws the guest's
         * layers wrongly there. Off: the phone's own driver, as before. A
         * phone without ANGLE, or where ANGLE cannot be loaded, uses its own
         * driver either way.
         */
        val angle: Boolean = true,
        /**
         * The guest's battery (container-layout.md section 2.3):
         * [BATTERY_HOST] follows this phone, [BATTERY_SIMULATED] shows
         * [batteryLevel] and [batteryCharging], [BATTERY_OFF] has no battery.
         * Unknown values read as host.
         */
        val battery: String = BATTERY_HOST,
        /** The simulated battery's charge, 0 to 100. */
        val batteryLevel: Int = 75,
        /** The simulated battery is charging. */
        val batteryCharging: Boolean = false,
        /**
         * The guest's GPS (gps.md): [GPS_OFF] gives it no position (the
         * default, as before), [GPS_HOST] sends this phone's location,
         * [GPS_SIMULATED] answers its GNSS HAL with NMEA sentences for
         * [gpsLat], [gpsLng] and [gpsAlt]. Unknown values read as off.
         */
        val gps: String = GPS_OFF,
        /** The simulated position's latitude in degrees, -90 to 90. */
        val gpsLat: Double = 39.9042,
        /** The simulated position's longitude in degrees, -180 to 180. */
        val gpsLng: Double = 116.4074,
        /** The simulated position's altitude in metres, -1000 to 20000. */
        val gpsAlt: Double = 43.5,
    ) {
        companion object {
            const val BATTERY_HOST = "host"
            const val BATTERY_SIMULATED = "simulated"
            const val BATTERY_OFF = "off"
            const val SENSORS_HOST = "host"
            const val SENSORS_SIMULATED = "simulated"
            const val SENSORS_OFF = "off"
            const val GPS_OFF = "off"
            const val GPS_SIMULATED = "simulated"
            const val GPS_HOST = "host"
        }
    }

    /** The battery modes: host (the phone's battery), simulated, off. */
    val BATTERY_MODES = listOf(Settings.BATTERY_HOST, Settings.BATTERY_SIMULATED, Settings.BATTERY_OFF)

    /** The motion-sensor modes: host (the phone's), simulated (fixed readings), off. */
    val SENSORS_MODES = listOf(Settings.SENSORS_HOST, Settings.SENSORS_SIMULATED, Settings.SENSORS_OFF)

    /** The GPS modes: host (the phone's location), simulated (a position set here), off. */
    val GPS_MODES = listOf(Settings.GPS_HOST, Settings.GPS_SIMULATED, Settings.GPS_OFF)

    fun romsDir(filesDir: File) = File(filesDir, "roms")

    fun containersDir(filesDir: File) = File(filesDir, "containers")

    fun roms(filesDir: File): List<Rom> =
        (romsDir(filesDir).listFiles() ?: emptyArray())
            .filter { it.isDirectory && !it.name.startsWith(".") }
            .mapNotNull { dir ->
                try {
                    val j = JSONObject(File(dir, "rom.json").readText())
                    Rom(
                        id = dir.name,
                        name = j.optString("name", dir.name),
                        androidApi = j.optInt("android_api"),
                        verified = File(dir, "rom.json.minisig").exists() && !File(dir, "UNVERIFIED").exists(),
                        bytes = File(dir, "rootfs.tar.zst").length(),
                        buildVersion = j.optJSONObject("build")?.optString("version")?.takeIf { it.isNotEmpty() },
                        abis = abis(j),
                    )
                } catch (_: Exception) {
                    null
                }
            }
            .sortedBy { it.name.lowercase() }

    fun containers(filesDir: File): List<Container> =
        (containersDir(filesDir).listFiles() ?: emptyArray())
            .filter { it.isDirectory && File(it, "root/system/build.prop").exists() }
            .map { dir ->
                val f = File(dir, "container.json")
                val j = try {
                    if (f.exists()) JSONObject(f.readText()) else null
                } catch (_: Exception) {
                    null
                }
                Container(
                    id = dir.name,
                    name = j?.optString("name")?.takeIf { it.isNotEmpty() }
                        ?: if (dir.name == Vm.DEFAULT_CONTAINER) "Main (development)" else dir.name,
                    romId = j?.optString("rom")?.takeIf { it.isNotEmpty() },
                    created = j?.optLong("created") ?: dir.lastModified(),
                    settings = parseSettings(j),
                    screen = parseScreen(j),
                    needs32Bit = needs32Bit(containerAbis(dir)),
                    androidApi = containerApi(dir),
                )
            }
            .sortedBy { it.created }

    private fun parseSettings(j: JSONObject?): Settings {
        val s = j?.optJSONObject("settings") ?: return Settings()
        return Settings(
            gpu = s.optBoolean("gpu", true),
            clipboard = s.optBoolean("clipboard", true),
            microphone = s.optBoolean("microphone", false),
            mixSound = s.optBoolean("mixSound", false),
            sensors = parseSensorsMode(s.opt("sensors")),
            rootForApps = s.optBoolean("su", false),
            blockAds = s.optBoolean("blockAds", true),
            translate32 = s.optBoolean("translate32", false),
            angle = s.optBoolean("angle", true),
            battery = s.optString("battery", Settings.BATTERY_HOST).takeIf { it in BATTERY_MODES } ?: Settings.BATTERY_HOST,
            batteryLevel = s.optInt("batteryLevel", 75).coerceIn(0, 100),
            batteryCharging = s.optBoolean("batteryCharging", false),
            gps = parseGpsMode(s.opt("gps")),
            gpsLat = parseCoordinate(s.opt("gpsLat"), 39.9042, -90.0, 90.0),
            gpsLng = parseCoordinate(s.opt("gpsLng"), 116.4074, -180.0, 180.0),
            gpsAlt = parseCoordinate(s.opt("gpsAlt"), 43.5, -1000.0, 20_000.0),
        )
    }

    /**
     * `sensors` in `container.json`: a mode string, or the older true/false
     * (true -> host, false -> off). Anything else reads as host, the default.
     */
    internal fun parseSensorsMode(value: Any?): String = when (value) {
        null -> Settings.SENSORS_HOST
        is Boolean -> if (value) Settings.SENSORS_HOST else Settings.SENSORS_OFF
        is String -> value.takeIf { it in SENSORS_MODES } ?: Settings.SENSORS_HOST
        else -> Settings.SENSORS_HOST
    }

    /**
     * `gps` in `container.json`: [Settings.GPS_HOST], [Settings.GPS_SIMULATED]
     * or [Settings.GPS_OFF]. Anything else reads as off, the default. An older
     * true/false value is not a mode here: it is not a position, so both read
     * as off.
     */
    internal fun parseGpsMode(value: Any?): String {
        val v = when (value) {
            is String -> value
            else -> return Settings.GPS_OFF
        }
        return if (v in GPS_MODES) v else Settings.GPS_OFF
    }

    /**
     * A coordinate from `container.json`: a finite number within [min]..[max];
     * anything else reads as [default].
     */
    internal fun parseCoordinate(value: Any?, default: Double, min: Double, max: Double): Double =
        (value as? Number)?.toDouble()?.takeIf { it.isFinite() && it in min..max } ?: default
    private fun parseScreen(j: JSONObject?): Screen {
        val d = j?.optJSONObject("display") ?: return Screen.DEFAULT
        val s = Screen(d.optInt("width"), d.optInt("height"), d.optInt("dpi"))
        return if (s.isValid) s else Screen.DEFAULT
    }

    /** The settings of the container in [dir]; defaults without `container.json`. */
    fun settings(dir: File): Settings = parseSettings(readJson(dir))

    /** The screen of the container in [dir]; the default without `container.json`. */
    fun screen(dir: File): Screen = parseScreen(readJson(dir))

    private fun readJson(dir: File): JSONObject? = try {
        File(dir, "container.json").takeIf { it.exists() }?.let { JSONObject(it.readText()) }
    } catch (_: Exception) {
        null
    }

    /**
     * Changes a container's name, settings and screen, keeping every other
     * field. Makes `container.json` for a container that has none (`main`
     * from `nb.py guest setup`).
     */
    fun updateContainer(dir: File, name: String, settings: Settings, screen: Screen) {
        require(screen.isValid) { "bad screen $screen" }
        val j = readJson(dir) ?: JSONObject().put("version", 1).put("id", dir.name).put("created", dir.lastModified())
        j.put("name", name)
        j.put(
            "settings",
            JSONObject().put("gpu", settings.gpu).put("clipboard", settings.clipboard)
                .put("microphone", settings.microphone).put("sensors", settings.sensors)
                .put("mixSound", settings.mixSound)
                .put("su", settings.rootForApps)
                .put("blockAds", settings.blockAds).put("translate32", settings.translate32)
                .put("angle", settings.angle)
                .put("battery", settings.battery)
                .put("batteryLevel", settings.batteryLevel.coerceIn(0, 100))
                .put("batteryCharging", settings.batteryCharging)
                .put("gps", settings.gps)
                .put("gpsLat", settings.gpsLat.coerceIn(-90.0, 90.0))
                .put("gpsLng", settings.gpsLng.coerceIn(-180.0, 180.0))
                .put("gpsAlt", settings.gpsAlt.coerceIn(-1000.0, 20_000.0)),
        )
        j.put("display", displayJson(screen))
        writeJson(dir, j)
    }

    private fun displayJson(s: Screen) = JSONObject().put("width", s.width).put("height", s.height).put("dpi", s.dpi)

    private fun writeJson(dir: File, j: JSONObject) {
        val tmp = File(dir, "container.json.tmp")
        tmp.writeText(j.toString(2) + "\n")
        if (!tmp.renameTo(File(dir, "container.json"))) throw IllegalStateException("cannot write container.json")
    }

    /** Writes `container.json` (container-layout.md section 2). */
    fun writeContainerJson(dir: File, id: String, name: String, romId: String, screen: Screen) {
        val j = JSONObject()
            .put("version", 1)
            .put("id", id)
            .put("name", name)
            .put("rom", romId)
            .put("created", System.currentTimeMillis())
            .put("root_path", File(dir, "root").absolutePath)
            .put("display", displayJson(screen))
        writeJson(dir, j)
    }

    /**
     * A container id for [name]: lower case letters, digits and dashes, at
     * most 32 characters, not in [taken] (container-layout.md section 1).
     */
    fun newId(name: String, taken: Set<String>): String {
        val base = name.lowercase()
            .map { if (it in 'a'..'z' || it in '0'..'9') it else '-' }
            .joinToString("")
            .split('-').filter { it.isNotEmpty() }.joinToString("-")
            .take(24)
            .trimEnd('-')
            .ifEmpty { "vm" }
        if (base !in taken) return base
        var n = 2
        while ("$base-$n" in taken) n++
        return "$base-$n"
    }

    /**
     * Bytes a tree takes, without following symlinks (a container links to
     * the phone's shared folder). Slow for a big tree: call off the main
     * thread.
     */
    fun treeBytes(dir: File): Long {
        var total = 0L
        try {
            Files.walkFileTree(dir.toPath(), object : SimpleFileVisitor<Path>() {
                override fun visitFile(file: Path, attrs: BasicFileAttributes): FileVisitResult {
                    if (attrs.isRegularFile) total += attrs.size()
                    return FileVisitResult.CONTINUE
                }

                override fun visitFileFailed(file: Path, exc: java.io.IOException): FileVisitResult =
                    FileVisitResult.CONTINUE
            })
        } catch (_: Exception) {
        }
        return total
    }
}
