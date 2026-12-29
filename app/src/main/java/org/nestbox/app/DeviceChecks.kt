package org.nestbox.app

import androidx.annotation.StringRes

/**
 * Card K6: what the phone must offer for a guest to run, and how to fix
 * what it lacks. Pure logic, unit-tested on the build machine; the facts
 * come from [DeviceProbe]. Spec: docs/specs/onboarding.md.
 */
object DeviceChecks {
    enum class Id { ABI, PAGE_SIZE, FREE_SPACE, PHANTOM, BATTERY }

    /** UNKNOWN: it could not be read without more rights (root, Shizuku). */
    enum class State { PASS, WARN, FAIL, UNKNOWN }

    /** How a check can be fixed from the app. */
    enum class Fix {
        /** Shell commands as root or through Shizuku; [Check.commands]. */
        SHELL,
        /** The system's dialog for the battery-optimisation exemption. */
        BATTERY_DIALOG,
    }

    data class Check(
        val id: Id,
        val state: State,
        @StringRes val titleRes: Int,
        @StringRes val detailRes: Int,
        /** Arguments for [detailRes]. */
        val detailArgs: List<Any> = emptyList(),
        val fix: Fix? = null,
        /** For [Fix.SHELL]: what to run, also shown for `adb shell`. */
        val commands: List<String> = emptyList(),
    )

    /**
     * The phantom-process killer's settings. [read] is false when they could
     * not be read; [limit] is null when the setting is unset (Android then
     * uses [PHANTOM_DEFAULT]).
     */
    data class Phantom(
        val read: Boolean,
        val limit: Int? = null,
        /** Android 14+: "Disable child process restrictions" is on. */
        val monitorDisabled: Boolean? = null,
    )

    data class Facts(
        val abis: List<String>,
        val pageSize: Long,
        val freeBytes: Long,
        val sdk: Int,
        val phantom: Phantom,
        val batteryExempt: Boolean,
    )

    const val HOST_ABI = "arm64-v8a"
    const val PAGE_SIZE = 4096L

    /** Below this, a ROM import and one virtual phone may not fit. */
    const val FREE_FAIL = 1L shl 30
    /** Below this, a second virtual phone may not fit. */
    const val FREE_WARN = 4L shl 30

    /** Android's default when `max_phantom_processes` is unset. */
    const val PHANTOM_DEFAULT = 32
    /** A guest has 40 to 80 processes; other apps (Termux) count too. */
    const val PHANTOM_OK = 256
    /** What the fix sets: no limit. */
    const val PHANTOM_MAX = Int.MAX_VALUE

    /** The commands that lift the phantom-process limit on [sdk]. */
    fun phantomCommands(sdk: Int): List<String> = buildList {
        // Without this, the next config sync from the server can undo it.
        add("device_config set_sync_disabled_for_tests persistent")
        add("device_config put activity_manager max_phantom_processes $PHANTOM_MAX")
        if (sdk >= 34) add("settings put global settings_enable_monitor_phantom_procs false")
    }

    /** The commands that read what [phantomCommands] set. */
    const val PHANTOM_READ =
        "device_config get activity_manager max_phantom_processes; " +
            "settings get global settings_enable_monitor_phantom_procs"

    /** Parses the two lines [PHANTOM_READ] prints. */
    fun parsePhantom(output: String): Phantom {
        val lines = output.lines().map { it.trim() }.filter { it.isNotEmpty() }
        if (lines.size < 2) return Phantom(read = false)
        return Phantom(
            read = true,
            limit = lines[0].toIntOrNull(),
            monitorDisabled = lines[1] == "false",
        )
    }

    fun evaluate(f: Facts): List<Check> = listOf(abi(f), pageSize(f), freeSpace(f), phantom(f), battery(f))

    /** True when nothing stops a guest from running. */
    fun canRun(checks: List<Check>) = checks.none { it.state == State.FAIL }

    private fun abi(f: Facts): Check {
        val ok = HOST_ABI in f.abis
        return Check(
            Id.ABI,
            if (ok) State.PASS else State.FAIL,
            R.string.check_abi_title,
            if (ok && f.abis.any { it != HOST_ABI }) {
                R.string.check_abi_supported_mixed
            } else if (ok) {
                // 64-bit only (POCO F6, Pixels from the 7): nb-a32 runs the
                // 32-bit code of older systems (arm32-translation.md).
                R.string.check_abi_supported_64only
            } else {
                if (f.abis.isEmpty()) R.string.check_abi_unsupported_none else R.string.check_abi_unsupported
            },
            when {
                ok && f.abis.any { it != HOST_ABI } -> listOf(f.abis.joinToString(", "))
                ok -> listOf(HOST_ABI)
                f.abis.isEmpty() -> listOf(HOST_ABI)
                else -> listOf(f.abis.joinToString(", "), HOST_ABI)
            },
        )
    }

    private fun pageSize(f: Facts): Check {
        val ok = f.pageSize == PAGE_SIZE
        return Check(
            Id.PAGE_SIZE,
            if (ok) State.PASS else State.FAIL,
            R.string.check_page_title,
            if (ok) R.string.check_page_ok else R.string.check_page_bad,
            if (ok) emptyList() else listOf(f.pageSize / 1024),
        )
    }

    private fun freeSpace(f: Facts): Check {
        val free = formatBytes(f.freeBytes)
        return when {
            f.freeBytes < FREE_FAIL -> Check(
                Id.FREE_SPACE, State.FAIL, R.string.check_free_title,
                R.string.check_free_fail, listOf(free),
            )
            f.freeBytes < FREE_WARN -> Check(
                Id.FREE_SPACE, State.WARN, R.string.check_free_title,
                R.string.check_free_warn, listOf(free),
            )
            else -> Check(Id.FREE_SPACE, State.PASS, R.string.check_free_title, R.string.check_free_ok, listOf(free))
        }
    }

    private fun phantom(f: Facts): Check {
        val title = R.string.check_phantom_title
        if (f.sdk < 31) {
            return Check(Id.PHANTOM, State.PASS, title, R.string.check_phantom_no_limit, listOf(androidName(f.sdk)))
        }
        val p = f.phantom
        val commands = phantomCommands(f.sdk)
        if (!p.read) {
            return Check(
                Id.PHANTOM, State.UNKNOWN, title,
                R.string.check_phantom_unknown,
                fix = Fix.SHELL, commands = commands,
            )
        }
        if (p.monitorDisabled == true) {
            return Check(Id.PHANTOM, State.PASS, title, R.string.check_phantom_disabled)
        }
        val limit = p.limit ?: PHANTOM_DEFAULT
        return if (limit >= PHANTOM_OK) {
            if (limit == Int.MAX_VALUE) {
                Check(Id.PHANTOM, State.PASS, title, R.string.check_phantom_limit_none)
            } else {
                Check(Id.PHANTOM, State.PASS, title, R.string.check_phantom_limit_ok, listOf(limit))
            }
        } else {
            Check(
                Id.PHANTOM, State.FAIL, title,
                if (p.limit == null) R.string.check_phantom_limit_bad_default else R.string.check_phantom_limit_bad,
                listOf(limit),
                fix = Fix.SHELL, commands = commands,
            )
        }
    }

    private fun battery(f: Facts): Check = if (f.batteryExempt) {
        Check(Id.BATTERY, State.PASS, R.string.check_battery_title, R.string.check_battery_ok)
    } else {
        Check(
            Id.BATTERY, State.WARN, R.string.check_battery_title,
            R.string.check_battery_warn,
            fix = Fix.BATTERY_DIALOG,
        )
    }

    private fun androidName(sdk: Int) = when (sdk) {
        29 -> "10"
        30 -> "11"
        else -> "API $sdk"
    }
}
