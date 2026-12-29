package org.nestbox.app

import androidx.annotation.StringRes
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
    private fun msg(@StringRes id: Int, vararg args: Any): UiText = UiText(id, args.toList())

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
    fun notAnApp(a: Archive): UiText = when {
        !a.isZip -> msg(R.string.apk_not_app)
        !a.hasManifest && a.innerApks > 0 -> msg(R.string.apk_app_bundle)
        !a.hasManifest -> msg(R.string.apk_no_manifest)
        else -> msg(R.string.apk_damaged)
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
    fun problem(app: App, sys: System): UiText? {
        val here = systemName(sys.api)
        val inBrackets = shortName(sys.api)
        if (sys.api > 0 && app.minSdk > sys.api) {
            return msg(R.string.apk_needs_android, app.label, systemName(app.minSdk), here)
        }
        if (app.nativeAbis.isNotEmpty() && sys.abis.isNotEmpty() && app.nativeAbis.none { it in sys.abis }) {
            val arm = app.nativeAbis - X86
            return when {
                arm.isEmpty() -> msg(R.string.apk_no_arm_code, app.label, abiNames(app.nativeAbis))
                arm.all { it == Library.ARM64 } -> msg(R.string.apk_only_64bit, app.label, inBrackets)
                arm.none { it == Library.ARM64 } && sys.abis.all { it == Library.ARM64 } ->
                    msg(R.string.apk_only_32bit, app.label, inBrackets)
                else -> msg(R.string.apk_wrong_abi, app.label, abiNames(app.nativeAbis), inBrackets)
            }
        }
        if (!app.v1Signed && sys.api in 1..23) {
            return msg(R.string.apk_v2_only, app.label, here)
        }
        if (sys.api >= FIRST_ENFORCING_API && sys.minTargetSdk > 0 && app.targetSdk in 1 until sys.minTargetSdk) {
            return msg(
                R.string.apk_old_target,
                app.label, systemName(app.targetSdk), here, systemName(sys.minTargetSdk),
            )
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

    private fun abiNames(abis: Set<String>): UiList = UiList(
        abis.sorted().map { abi ->
            when (abi) {
                "x86", "x86_64" -> msg(R.string.apk_abi_x86, abi)
                Library.ARM64 -> msg(R.string.apk_abi_arm64)
                ARM32, ARM_OLD -> msg(R.string.apk_abi_arm32)
                else -> abi
            }
        }.distinct(),
        R.string.apk_list_and,
    )

    /**
     * Where [app] would go instead: the user's other virtual phones, else
     * their installed systems, else the catalog's. Null if nowhere.
     */
    fun hint(
        app: App,
        phones: List<Pair<String, System>>,
        roms: List<System>,
        catalog: List<System>,
    ): UiText? {
        phones.filter { fits(app, it.second) }.map { "\"${it.first}\"" }.takeIf { it.isNotEmpty() }?.let {
            return if (it.size == 1) msg(R.string.apk_hint_phone, it[0])
            else msg(R.string.apk_hint_phones, orList(it.take(4)))
        }
        versions(app, roms)?.let { return msg(R.string.apk_hint_make_phone, it) }
        versions(app, catalog)?.let { return msg(R.string.apk_hint_get_system, it) }
        return null
    }

    private fun versions(app: App, systems: List<System>): UiText? =
        systems.filter { fits(app, it) }.map { it.api }.distinct().sorted()
            .map { Library.androidVersion(it) ?: "API $it" }
            .takeIf { it.isNotEmpty() }
            ?.let { msg(R.string.apk_android_versions, orList(it)) }

    private fun orList(items: List<String>): UiList = UiList(items, R.string.apk_list_or)

    // ---- The guest's answer.

    /**
     * The reason the guest's `pm install` gives in [output], in words where
     * we know it. [app] and [sys] add the versions where they help.
     */
    fun pmFailure(output: String, app: App?, sys: System?): UiText {
        val text = output.trim()
        val m = Regex("""Failure \[([A-Z_]+)(?::\s*([^\]]*))?]""").find(text)
        val code = m?.groupValues?.get(1)
        val detail = m?.groupValues?.get(2)?.trim().orEmpty()
        val name: Any = app?.label ?: UiText(R.string.apk_the_app)
        val here = sys?.takeIf { it.api > 0 }?.let { systemName(it.api) }
        val inBrackets = sys?.takeIf { it.api > 0 }?.let { shortName(it.api) }
        if (code == null) {
            return when {
                text.isEmpty() -> msg(R.string.apk_pm_no_answer)
                "timed out" in text -> msg(R.string.apk_pm_too_long)
                "Could not access the Package Manager" in text || "Can't find service: package" in text ||
                    "Is the system running" in text -> msg(R.string.apk_pm_still_starting)
                else -> msg(R.string.apk_pm_refused, text.lines().last().take(300))
            }
        }
        return when (code) {
            "INSTALL_FAILED_OLDER_SDK" -> {
                val needs = app?.minSdk?.takeIf { it > 0 }
                    ?: Regex("""#(\d+)""").find(detail)?.groupValues?.get(1)?.toIntOrNull()
                when {
                    needs == null -> msg(R.string.apk_pm_needs_newer, name)
                    here != null -> msg(R.string.apk_needs_android, name, systemName(needs), here)
                    else -> msg(R.string.apk_pm_needs_android_no_here, name, systemName(needs))
                }
            }
            "INSTALL_FAILED_NEWER_SDK" ->
                if (here != null) msg(R.string.apk_pm_older_android_here, name, here)
                else msg(R.string.apk_pm_older_android, name)
            "INSTALL_FAILED_DEPRECATED_SDK_VERSION" ->
                if (inBrackets != null) msg(R.string.apk_pm_deprecated_here, name, inBrackets)
                else msg(R.string.apk_pm_deprecated, name)
            "INSTALL_FAILED_NO_MATCHING_ABIS", "INSTALL_FAILED_CPU_ABI_INCOMPATIBLE" ->
                if (inBrackets != null) msg(R.string.apk_pm_no_abi_here, name, inBrackets)
                else msg(R.string.apk_pm_no_abi, name)
            "INSTALL_FAILED_INSUFFICIENT_STORAGE", "INSTALL_FAILED_MEDIA_UNAVAILABLE" ->
                msg(R.string.apk_pm_no_storage)
            "INSTALL_PARSE_FAILED_NO_CERTIFICATES" ->
                if (app?.v1Signed == false && sys != null && sys.api in 1..23)
                    msg(R.string.apk_pm_v2_only, name)
                else msg(R.string.apk_pm_unsigned, name)
            "INSTALL_PARSE_FAILED_INCONSISTENT_CERTIFICATES", "INSTALL_PARSE_FAILED_CERTIFICATE_ENCODING" ->
                msg(R.string.apk_pm_bad_signature, name)
            "INSTALL_FAILED_UPDATE_INCOMPATIBLE", "INSTALL_FAILED_ALREADY_EXISTS", "INSTALL_FAILED_DUPLICATE_PACKAGE" ->
                msg(R.string.apk_pm_other_version, name)
            "INSTALL_FAILED_SHARED_USER_INCOMPATIBLE" ->
                msg(R.string.apk_pm_shared_user, name)
            "INSTALL_FAILED_VERSION_DOWNGRADE" ->
                msg(R.string.apk_pm_newer_installed, name)
            "INSTALL_FAILED_PERMISSION_MODEL_DOWNGRADE" ->
                msg(R.string.apk_pm_older_installed, name)
            "INSTALL_FAILED_CONFLICTING_PROVIDER", "INSTALL_FAILED_DUPLICATE_PERMISSION" ->
                if (detail.isNotEmpty()) msg(R.string.apk_pm_conflict_details, name, detail)
                else msg(R.string.apk_pm_conflict, name)
            "INSTALL_FAILED_MISSING_SHARED_LIBRARY" -> {
                val lib = Regex("""shared library:?\s+([\w.]+)""").find(detail)?.groupValues?.get(1)
                when {
                    lib != null && lib.startsWith("com.google") -> msg(R.string.apk_pm_google_library, name, lib)
                    lib != null -> msg(R.string.apk_pm_missing_library, name, lib)
                    else -> msg(R.string.apk_pm_missing_library_any, name)
                }
            }
            "INSTALL_FAILED_MISSING_FEATURE" ->
                Regex("""feature:?\s+([\w.]+)""").find(detail)?.groupValues?.get(1)?.let {
                    msg(R.string.apk_pm_missing_feature_here, name, it)
                } ?: msg(R.string.apk_pm_missing_feature, name)
            "INSTALL_FAILED_MISSING_SPLIT" ->
                msg(R.string.apk_pm_missing_split, name)
            "INSTALL_FAILED_TEST_ONLY" ->
                msg(R.string.apk_pm_test_only, name)
            "INSTALL_FAILED_INVALID_APK", "INSTALL_PARSE_FAILED_NOT_APK", "INSTALL_PARSE_FAILED_UNEXPECTED_EXCEPTION",
            "INSTALL_PARSE_FAILED_BAD_MANIFEST", "INSTALL_PARSE_FAILED_MANIFEST_MALFORMED",
            "INSTALL_PARSE_FAILED_MANIFEST_EMPTY", "INSTALL_PARSE_FAILED_BAD_PACKAGE_NAME",
            "INSTALL_PARSE_FAILED_BAD_SHARED_USER_ID", "INSTALL_FAILED_BAD_DEX_METADATA", "INSTALL_FAILED_INVALID_URI" ->
                if (inBrackets != null) msg(R.string.apk_pm_cannot_read_here, name, inBrackets)
                else msg(R.string.apk_pm_cannot_read, name)
            "INSTALL_FAILED_DEXOPT" ->
                if (here != null) msg(R.string.apk_pm_dexopt_here, name, here)
                else msg(R.string.apk_pm_dexopt, name)
            "INSTALL_FAILED_VERIFICATION_FAILURE", "INSTALL_FAILED_VERIFICATION_TIMEOUT" ->
                msg(R.string.apk_pm_app_checker, name)
            "INSTALL_FAILED_USER_RESTRICTED" -> msg(R.string.apk_pm_user_restricted)
            "INSTALL_FAILED_UID_CHANGED" ->
                msg(R.string.apk_pm_uid_changed, name)
            "INSTALL_FAILED_CONTAINER_ERROR", "INSTALL_FAILED_INVALID_INSTALL_LOCATION" ->
                msg(R.string.apk_pm_sd_card, name)
            "INSTALL_FAILED_ABORTED", "INSTALL_FAILED_INTERNAL_ERROR" ->
                msg(R.string.apk_pm_failed, name, code)
            else ->
                if (detail.isNotEmpty()) msg(R.string.apk_pm_refused_detail, code, detail)
                else msg(R.string.apk_pm_refused, code)
        }
    }
}
