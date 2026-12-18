package org.nestbox.app

import org.json.JSONObject
import java.io.File
import java.util.zip.ZipFile

/**
 * Why an app cannot go into a virtual phone, in words (docs/specs/apps-and-files.md
 * section 1.1): checks made on the phone before the guest's `pm` is asked,
 * and the guest's own failure codes. Pure functions over [App] and [System]
 * facts, so the unit tests need neither an APK nor a guest.
 */
object ApkCheck {
    /** What the phone learned about the APK. */
    data class App(
        val label: String,
        val minSdk: Int,
        val targetSdk: Int,
        /** The ABIs of its native code (`lib/<abi>/`); empty for an app without any. */
        val nativeAbis: Set<String> = emptySet(),
        /** Has a JAR (v1) signature, the only kind Android before 7.0 checks. */
        val v1Signed: Boolean = true,
    )

    /** A system an app could go into: a virtual phone, an installed ROM or one in the catalog. */
    data class System(
        val api: Int,
        /** The ABIs its package manager accepts, best first. */
        val abis: List<String>,
        /** `ro.build.version.min_supported_target_sdk`; 0 if none. */
        val minTargetSdk: Int = 0,
    )

    /** What the file is, as a zip. */
    data class Archive(
        val isZip: Boolean,
        val hasManifest: Boolean = false,
        /** APK files inside: an app bundle (`.apks`, `.xapk`, `.apkm`). */
        val innerApks: Int = 0,
        val nativeAbis: Set<String> = emptySet(),
        val v1Signed: Boolean = false,
    )

    /** The Android 14 rule: apps older than this cannot be installed where the system sets it. */
    private const val FIRST_ENFORCING_API = 34

    private const val ARM32 = "armeabi-v7a"
    private const val ARM_OLD = "armeabi"
    private val X86 = setOf("x86", "x86_64", "mips", "mips64", "riscv64")

    fun archive(file: File): Archive = try {
        ZipFile(file).use { zip ->
            var manifest = false
            var apks = 0
            var v1 = false
            val abis = mutableSetOf<String>()
            for (e in zip.entries()) {
                val n = e.name
                when {
                    n == "AndroidManifest.xml" -> manifest = true
                    n.endsWith(".apk", ignoreCase = true) && !n.startsWith("assets/") && !n.startsWith("res/") -> apks++
                    n.startsWith("lib/") && n.endsWith(".so") -> n.split('/').getOrNull(1)?.let { abis += it }
                    n.startsWith("META-INF/") && n.count { it == '/' } == 1 &&
                        (n.endsWith(".RSA") || n.endsWith(".DSA") || n.endsWith(".EC")) -> v1 = true
                }
            }
            Archive(true, manifest, apks, abis, v1)
        }
    } catch (_: Exception) {
        Archive(false)
    }

    /** Why a file that the phone's parser refused is no app. */
    fun notAnApp(a: Archive): String = when {
        !a.isZip -> "This file is not an Android app (APK)."
        !a.hasManifest && a.innerApks > 0 ->
            "This is an app bundle (APKS, XAPK or APKM): the app is split over several APK files. " +
                "Nestbox installs single APK files only. Look for a single-APK (\"universal\") download of the app."
        !a.hasManifest -> "This file is not an Android app (APK): it has no app manifest."
        else -> "The APK is damaged or incomplete, so it cannot be read. Download it again."
    }

    // ---- The system's facts.

    /** A container's system: its build.prop first (exact), its ROM manifest second. */
    fun system(dir: File): System {
        val props = try {
            File(dir, "root/system/build.prop").readLines()
        } catch (_: Exception) {
            emptyList()
        }
        val api = Library.containerApi(dir)
        val abis = abisFromBuildProp(props).ifEmpty {
            val rom = try {
                Library.abis(JSONObject(File(dir, "rom.json").readText()))
            } catch (_: Exception) {
                emptyList()
            }
            withOldArm(rom)
        }
        return System(api, abis, prop(props, "ro.build.version.min_supported_target_sdk")?.toIntOrNull() ?: 0)
    }

    /** The system of an installed ROM. */
    fun system(rom: Library.Rom) = System(rom.androidApi, withOldArm(rom.abis))

    /** The system of a catalog entry. */
    fun system(e: RomCatalog.Entry) = System(e.androidApi, withOldArm(e.abis))

    /** Where 32-bit ARM runs, the older `armeabi` code does too. */
    private fun withOldArm(abis: List<String>) =
        if (ARM32 in abis && ARM_OLD !in abis) abis + ARM_OLD else abis

    private fun prop(lines: List<String>, key: String): String? =
        lines.firstOrNull { it.startsWith("$key=") }?.substringAfter('=')?.trim()

    /**
     * The ABIs a build.prop names: `abilist` (5.0 and newer; under
     * `ro.system.` from 12), else the old `abi` and `abi2`.
     */
    fun abisFromBuildProp(lines: List<String>): List<String> {
        for (key in listOf("ro.product.cpu.abilist", "ro.system.product.cpu.abilist")) {
            prop(lines, key)?.split(',')?.map { it.trim() }?.filter { it.isNotEmpty() }
                ?.takeIf { it.isNotEmpty() }?.let { return it }
        }
        return listOfNotNull(prop(lines, "ro.product.cpu.abi"), prop(lines, "ro.product.cpu.abi2"))
            .filter { it.isNotEmpty() }
    }

    // ---- The checks.

    /** Why [app] cannot go into [sys] (without the hint); null: nothing the phone can see. */
    fun problem(app: App, sys: System): String? {
        val here = systemName(sys.api)
        val inBrackets = shortName(sys.api)
        if (sys.api > 0 && app.minSdk > sys.api) {
            return "${app.label} needs ${systemName(app.minSdk)} or newer. This virtual phone runs $here."
        }
        if (app.nativeAbis.isNotEmpty() && sys.abis.isNotEmpty() && app.nativeAbis.none { it in sys.abis }) {
            val arm = app.nativeAbis - X86
            return when {
                arm.isEmpty() ->
                    "${app.label} has code only for ${abiNames(app.nativeAbis)} processors. " +
                        "Virtual phones run ARM code, so it cannot work in any of them."
                arm.all { it == Library.ARM64 } ->
                    "${app.label} has 64-bit code only, and this virtual phone ($inBrackets) runs 32-bit apps only."
                arm.none { it == Library.ARM64 } && sys.abis.all { it == Library.ARM64 } ->
                    "${app.label} has 32-bit code only, and this virtual phone ($inBrackets) runs 64-bit apps only."
                else ->
                    "${app.label} has code only for ${abiNames(app.nativeAbis)}, which this virtual phone ($inBrackets) cannot run."
            }
        }
        if (!app.v1Signed && sys.api in 1..23) {
            return "${app.label} is signed only with the newer APK signature scheme, which Android before 7.0 " +
                "cannot check. This virtual phone runs $here."
        }
        if (sys.api >= FIRST_ENFORCING_API && sys.minTargetSdk > 0 && app.targetSdk in 1 until sys.minTargetSdk) {
            return "${app.label} was made for ${systemName(app.targetSdk)}, too old for $here, which installs " +
                "apps made for ${systemName(sys.minTargetSdk)} or newer only."
        }
        return null
    }

    fun fits(app: App, sys: System) = problem(app, sys) == null

    /**
     * `pm install`'s options: -r replaces an installed version, -d allows
     * a downgrade of it; -t allows a test build (Android Studio's "Run");
     * -f ([internal]) keeps the app in internal storage: an app with
     * `installLocation="preferExternal"` (Glow Hockey) is otherwise put on
     * an SD card the guest does not have (INSTALL_FAILED_CONTAINER_ERROR,
     * seen on 4.4 and 5.1).
     */
    fun pmFlags(testOnly: Boolean, internal: Boolean = true): List<String> =
        listOf("-r", "-d") +
            (if (testOnly) listOf("-t") else emptyList()) +
            (if (internal) listOf("-f") else emptyList())

    /** pm refused an option rather than the app. */
    fun unknownOption(output: String) =
        "Unknown option" in output || "Illegal option" in output

    /**
     * Whether `pm install` said "Success". Android 11 and newer print
     * SELinux noise ("Unknown class file") without a line break before it.
     */
    fun pmSucceeded(output: String) =
        output.lineSequence().any { it.trim().endsWith("Success") } &&
            !output.contains("Failure [")

    /** "Android 7.1, API 25", for inside brackets. */
    private fun shortName(api: Int): String =
        Library.androidVersion(api)?.let { "Android $it, API $api" } ?: "API $api"

    /** "Android 7.1 (API 25)". */
    fun systemName(api: Int): String =
        Library.androidVersion(api)?.let { "Android $it (API $api)" } ?: "API $api"

    private fun abiNames(abis: Set<String>): String = abis.sorted().map {
        when (it) {
            "x86", "x86_64" -> "Intel/AMD ($it)"
            Library.ARM64 -> "64-bit ARM"
            ARM32, ARM_OLD -> "32-bit ARM"
            else -> it
        }
    }.distinct().joinToString(" and ")

    /**
     * Where [app] would go instead: the user's other virtual phones, else
     * their installed systems, else the catalog's. Null if nowhere.
     */
    fun hint(
        app: App,
        phones: List<Pair<String, System>>,
        roms: List<System>,
        catalog: List<System>,
    ): String? {
        phones.filter { fits(app, it.second) }.map { "\"${it.first}\"" }.takeIf { it.isNotEmpty() }?.let {
            return if (it.size == 1) "Your virtual phone ${it[0]} can run it."
            else "Your virtual phones ${orList(it.take(4))} can run it."
        }
        versions(app, roms)?.let { return "Make a virtual phone with $it to run it." }
        versions(app, catalog)?.let { return "Get $it on the Systems tab and make a virtual phone with it." }
        return null
    }

    private fun versions(app: App, systems: List<System>): String? =
        systems.filter { fits(app, it) }.map { it.api }.distinct().sorted()
            .map { Library.androidVersion(it) ?: "API $it" }
            .takeIf { it.isNotEmpty() }
            ?.let { "Android " + orList(it) }

    private fun orList(items: List<String>): String =
        if (items.size == 1) items[0] else items.dropLast(1).joinToString(", ") + " or " + items.last()

    // ---- The guest's answer.

    /**
     * The reason the guest's `pm install` gives in [output], in words where
     * we know it. [app] and [sys] add the versions where they help.
     */
    fun pmFailure(output: String, app: App?, sys: System?): String {
        val text = output.trim()
        val m = Regex("""Failure \[([A-Z_]+)(?::\s*([^\]]*))?]""").find(text)
        val code = m?.groupValues?.get(1)
        val detail = m?.groupValues?.get(2)?.trim().orEmpty()
        val name = app?.label ?: "The app"
        val here = sys?.takeIf { it.api > 0 }?.let { systemName(it.api) }
        val inBrackets = sys?.takeIf { it.api > 0 }?.let { shortName(it.api) }
        if (code == null) {
            return when {
                text.isEmpty() -> "The virtual phone did not answer. Wait until it has fully started, then try again."
                "timed out" in text ->
                    "The virtual phone took too long to install the app. It may be busy: try again, or restart it."
                "Could not access the Package Manager" in text || "Can't find service: package" in text ||
                    "Is the system running" in text ->
                    "The virtual phone is still starting. Wait until its home screen shows, then try again."
                else -> "The virtual phone refused it: " + text.lines().last().take(300)
            }
        }
        return when (code) {
            "INSTALL_FAILED_OLDER_SDK" -> {
                val needs = app?.minSdk?.takeIf { it > 0 }
                    ?: Regex("""#(\d+)""").find(detail)?.groupValues?.get(1)?.toIntOrNull()
                if (needs != null) "$name needs ${systemName(needs)} or newer" + (here?.let { ". This virtual phone runs $it." } ?: ".")
                else "$name needs a newer Android than this virtual phone has."
            }
            "INSTALL_FAILED_NEWER_SDK" -> "$name is made for an older Android" + (here?.let { " than $it" } ?: "") + " and refuses to install on it."
            "INSTALL_FAILED_DEPRECATED_SDK_VERSION" ->
                "$name was made for an Android version too old for this virtual phone" + (inBrackets?.let { " ($it)" } ?: "") + ". Try an older system."
            "INSTALL_FAILED_NO_MATCHING_ABIS", "INSTALL_FAILED_CPU_ABI_INCOMPATIBLE" ->
                "$name has no code for this virtual phone's processor" + (inBrackets?.let { " ($it)" } ?: "") + "."
            "INSTALL_FAILED_INSUFFICIENT_STORAGE", "INSTALL_FAILED_MEDIA_UNAVAILABLE" ->
                "Not enough free storage. Virtual phones keep their apps in your phone's storage: free some space and try again."
            "INSTALL_PARSE_FAILED_NO_CERTIFICATES" ->
                if (app?.v1Signed == false && sys != null && sys.api in 1..23)
                    "$name is signed only with the newer APK signature scheme, which Android before 7.0 cannot check."
                else "$name is not signed, or its signature cannot be read. Android installs signed apps only."
            "INSTALL_PARSE_FAILED_INCONSISTENT_CERTIFICATES", "INSTALL_PARSE_FAILED_CERTIFICATE_ENCODING" ->
                "The signature of $name does not match its contents: the APK was changed after signing, or is damaged."
            "INSTALL_FAILED_UPDATE_INCOMPATIBLE", "INSTALL_FAILED_ALREADY_EXISTS", "INSTALL_FAILED_DUPLICATE_PACKAGE" ->
                "Another version of $name, signed by someone else, is installed in this virtual phone. " +
                    "Uninstall that one there first."
            "INSTALL_FAILED_SHARED_USER_INCOMPATIBLE" ->
                "$name wants to share its data with a built-in app of this virtual phone, but is signed differently. " +
                    "Built-in apps can only be replaced by their makers."
            "INSTALL_FAILED_VERSION_DOWNGRADE" ->
                "A newer version of $name is installed in this virtual phone. Uninstall it there first."
            "INSTALL_FAILED_PERMISSION_MODEL_DOWNGRADE" ->
                "This older version of $name cannot replace the one installed. Uninstall it in the virtual phone first."
            "INSTALL_FAILED_CONFLICTING_PROVIDER", "INSTALL_FAILED_DUPLICATE_PERMISSION" ->
                "Another app in this virtual phone already uses names $name needs (often another build of the same app). " +
                    "Uninstall that app there first." + (detail.takeIf { it.isNotEmpty() }?.let { "\n\nDetails: $it" } ?: "")
            "INSTALL_FAILED_MISSING_SHARED_LIBRARY" -> {
                val lib = Regex("""shared library:?\s+([\w.]+)""").find(detail)?.groupValues?.get(1)
                when {
                    lib != null && lib.startsWith("com.google") ->
                        "$name needs a Google library ($lib), and Nestbox's systems come without Google apps."
                    lib != null -> "$name needs the library $lib, which this virtual phone's system does not have."
                    else -> "$name needs a library this virtual phone's system does not have, often a Google one."
                }
            }
            "INSTALL_FAILED_MISSING_FEATURE" ->
                "$name needs a feature this virtual phone does not have" +
                    (Regex("""feature:?\s+([\w.]+)""").find(detail)?.groupValues?.get(1)?.let { " ($it)" } ?: "") + "."
            "INSTALL_FAILED_MISSING_SPLIT" ->
                "This APK is only part of $name: the rest is in other APK files (an app bundle). " +
                    "Look for a single-APK (\"universal\") download of the app."
            "INSTALL_FAILED_TEST_ONLY" ->
                "$name is a test build that this virtual phone's system refuses."
            "INSTALL_FAILED_INVALID_APK", "INSTALL_PARSE_FAILED_NOT_APK", "INSTALL_PARSE_FAILED_UNEXPECTED_EXCEPTION",
            "INSTALL_PARSE_FAILED_BAD_MANIFEST", "INSTALL_PARSE_FAILED_MANIFEST_MALFORMED",
            "INSTALL_PARSE_FAILED_MANIFEST_EMPTY", "INSTALL_PARSE_FAILED_BAD_PACKAGE_NAME",
            "INSTALL_PARSE_FAILED_BAD_SHARED_USER_ID", "INSTALL_FAILED_BAD_DEX_METADATA", "INSTALL_FAILED_INVALID_URI" ->
                "This virtual phone's system cannot read $name" + (inBrackets?.let { " ($it)" } ?: "") +
                    ". It was probably made for a newer Android, or the APK is damaged."
            "INSTALL_FAILED_DEXOPT" ->
                "This virtual phone could not prepare the code of $name. It may use a code format newer than " +
                    (here ?: "its Android") + " understands."
            "INSTALL_FAILED_VERIFICATION_FAILURE", "INSTALL_FAILED_VERIFICATION_TIMEOUT" ->
                "The virtual phone's app checker refused $name."
            "INSTALL_FAILED_USER_RESTRICTED" -> "Installing apps is turned off in this virtual phone's settings."
            "INSTALL_FAILED_UID_CHANGED" ->
                "Data of an earlier $name is left in the virtual phone and is in the way. Uninstall it there, then try again."
            "INSTALL_FAILED_CONTAINER_ERROR", "INSTALL_FAILED_INVALID_INSTALL_LOCATION" ->
                "$name asks to be installed on an SD card, which this virtual phone does not have."
            "INSTALL_FAILED_ABORTED", "INSTALL_FAILED_INTERNAL_ERROR" ->
                "The virtual phone failed while installing $name ($code). Try again; restarting the virtual phone may help."
            else -> "The virtual phone refused it: $code" + (detail.takeIf { it.isNotEmpty() }?.let { " ($it)" } ?: "")
        }
    }
}
