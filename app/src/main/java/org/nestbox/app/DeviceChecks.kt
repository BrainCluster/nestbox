package org.nestbox.app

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
        val title: String,
        val detail: String,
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
            "64-bit ARM processor",
            if (ok && f.abis.any { it != HOST_ABI }) {
                "Supported: ${f.abis.joinToString(", ")}."
            } else if (ok) {
                // 64-bit only (POCO F6, Pixels from the 7): nb-a32 runs the
                // 32-bit code of older systems (arm32-translation.md).
                "Supported: $HOST_ABI. This phone has no 32-bit support: Nestbox translates the 32-bit code of " +
                    "older systems and apps, which makes them slower."
            } else {
                "This phone offers ${f.abis.joinToString(", ").ifEmpty { "no ABI" }}. " +
                    "Nestbox needs $HOST_ABI."
            },
        )
    }

    private fun pageSize(f: Facts): Check {
        val ok = f.pageSize == PAGE_SIZE
        return Check(
            Id.PAGE_SIZE,
            if (ok) State.PASS else State.FAIL,
            "Memory page size",
            if (ok) {
                "4 KB, as the guest system expects."
            } else {
                "${f.pageSize / 1024} KB. The guest system is built for 4 KB pages; " +
                    "phones with larger pages are not supported yet."
            },
        )
    }

    private fun freeSpace(f: Facts): Check {
        val free = formatBytes(f.freeBytes)
        return when {
            f.freeBytes < FREE_FAIL -> Check(
                Id.FREE_SPACE, State.FAIL, "Free storage",
                "$free free. A ROM and one virtual phone need about 1 GB.",
            )
            f.freeBytes < FREE_WARN -> Check(
                Id.FREE_SPACE, State.WARN, "Free storage",
                "$free free. Enough for one virtual phone; each one grows with the apps in it.",
            )
            else -> Check(Id.FREE_SPACE, State.PASS, "Free storage", "$free free.")
        }
    }

    private fun phantom(f: Facts): Check {
        val title = "Background process limit"
        if (f.sdk < 31) {
            return Check(Id.PHANTOM, State.PASS, title, "Android ${androidName(f.sdk)} has no such limit.")
        }
        val p = f.phantom
        val commands = phantomCommands(f.sdk)
        if (!p.read) {
            return Check(
                Id.PHANTOM, State.UNKNOWN, title,
                "Android stops an app's background processes beyond a limit (32 by default), " +
                    "and a guest needs about 80. Reading the setting needs root, Shizuku or Wireless debugging.",
                Fix.SHELL, commands,
            )
        }
        if (p.monitorDisabled == true) {
            return Check(Id.PHANTOM, State.PASS, title, "Child process restrictions are turned off.")
        }
        val limit = p.limit ?: PHANTOM_DEFAULT
        return if (limit >= PHANTOM_OK) {
            Check(Id.PHANTOM, State.PASS, title, "Limit: ${describeLimit(limit)}.")
        } else {
            Check(
                Id.PHANTOM, State.FAIL, title,
                "Limit: $limit${if (p.limit == null) " (Android's default)" else ""}. " +
                    "A guest needs about 80 processes, so Android would stop it. " +
                    "Use Wireless debugging below to turn it off with no computer.",
                Fix.SHELL, commands,
            )
        }
    }

    private fun battery(f: Facts): Check = if (f.batteryExempt) {
        Check(Id.BATTERY, State.PASS, "Battery optimisation", "Nestbox is exempt, so a running guest keeps its network.")
    } else {
        Check(
            Id.BATTERY, State.WARN, "Battery optimisation",
            "When the screen is off, Android may cut a running guest's network or stop it. " +
                "An exemption prevents that.",
            Fix.BATTERY_DIALOG,
        )
    }

    private fun describeLimit(limit: Int) = if (limit == Int.MAX_VALUE) "none" else limit.toString()

    private fun androidName(sdk: Int) = when (sdk) {
        29 -> "10"
        30 -> "11"
        else -> "API $sdk"
    }
}
