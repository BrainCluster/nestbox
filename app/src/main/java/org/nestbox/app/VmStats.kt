package org.nestbox.app

import android.app.ActivityManager
import android.content.Context
import android.os.Process
import android.os.SystemClock
import android.system.Os
import android.system.OsConstants
import java.io.File

/**
 * A running virtual phone's numbers, from `/proc` (display-input.md
 * section 14). Every guest process runs as the app's own user and SELinux
 * domain, so the app may read theirs. Its own processes (the home screen's
 * and the slots' `:vm` processes, which also hold the GPU renderers) are
 * hidden from each other in a release build: Android makes them not
 * dumpable, and /proc is mounted with hidepid. So a slot's process tells
 * its id and memory itself ([VmClient.processOf]). Several phones can run at once (card P5): a phone's
 * processes are those under its slot's process, since its supervisor,
 * their ancestor, is that process's child.
 * Memory is PSS (`smaps_rollup`), so pages the processes share are counted
 * once; RSS where that cannot be read.
 */
object VmStats {
    data class Proc(
        val pid: Int,
        /** What the guest named it (see [displayName]). */
        val name: String,
        /** Proportional memory, in KB. */
        val memKb: Long,
        /** User and system CPU time so far, in clock ticks. */
        val cpuTicks: Long,
        /** When it started, in clock ticks since the phone booted. */
        val startTicks: Long,
        val ppid: Int = 0,
    )

    data class Sample(
        /** [SystemClock.elapsedRealtime] when taken. */
        val atMs: Long,
        val guest: List<Proc>,
        /** Nestbox's `:vm` process: the supervisor's services and the GPU renderer. */
        val service: Proc?,
        val phoneAvailKb: Long,
        val phoneTotalKb: Long,
    ) {
        val guestMemKb: Long get() = guest.sumOf { it.memKb }
        val guestCpuTicks: Long get() = guest.sumOf { it.cpuTicks }

        /** How long the guest has run: since its oldest process started. */
        fun uptimeMs(): Long? {
            val start = guest.minOfOrNull { it.startTicks } ?: return null
            return (atMs - start * 1000 / clockTicks).coerceAtLeast(0)
        }

        /** The processes using the most memory. */
        fun top(n: Int): List<Proc> = guest.sortedByDescending { it.memKb }.take(n)
    }

    /** Clock ticks a second; Linux's usual 100 where it cannot be asked (unit tests). */
    val clockTicks: Long by lazy {
        runCatching { Os.sysconf(OsConstants._SC_CLK_TCK) }.getOrNull()?.takeIf { it > 0 } ?: 100L
    }
    val cpus: Int by lazy { Runtime.getRuntime().availableProcessors().coerceAtLeast(1) }

    /** Reads it all; blocks for a few milliseconds per process: off the main thread. */
    fun sample(context: Context, slot: Int): Sample {
        val me = Process.myUid()
        val pkg = context.packageName
        val all = ArrayList<Proc>()
        val service = VmClient.processOf(slot)?.let { (pid, kb) -> Proc(pid, pkg + VmSlots.process(slot), kb, 0, 0) }
        for (dir in File("/proc").listFiles().orEmpty()) {
            val pid = dir.name.toIntOrNull() ?: continue
            val (cmd, p) = read(dir, pid, me) ?: continue
            // The app's own processes by their command line: their kernel
            // names are cut short (".nestbox.app:vm"). Only a debug build
            // sees them here.
            if (cmd != pkg && cmd?.startsWith("$pkg:") != true) all += p
        }
        val guest = service?.let { descendants(all, it.pid) } ?: emptyList()
        val mi = ActivityManager.MemoryInfo()
        context.getSystemService(ActivityManager::class.java)?.getMemoryInfo(mi)
        return Sample(SystemClock.elapsedRealtime(), guest, service, mi.availMem / 1024, mi.totalMem / 1024)
    }

    /** The processes in [procs] under [root], at any depth. */
    fun descendants(procs: List<Proc>, root: Int): List<Proc> {
        val children = procs.groupBy { it.ppid }
        val out = ArrayList<Proc>()
        val todo = ArrayDeque(listOf(root))
        while (todo.isNotEmpty()) {
            for (c in children[todo.removeFirst()].orEmpty()) {
                out += c
                todo += c.pid
            }
        }
        return out
    }

    /**
     * One process of the app's user with its command line's first word, or
     * null (another user's, gone, unreadable). Its name is the kernel's
     * (`comm`), which guest processes set as on a phone (`system_server`,
     * a cut-short package name); their command line is Nestbox's loader.
     */
    private fun read(dir: File, pid: Int, uid: Int): Pair<String?, Proc>? = try {
        val status = File(dir, "status").readText()
        if (uidOf(status) != uid) {
            null
        } else {
            val stat = parseStat(File(dir, "stat").readText())
            val cmd = cmdlineName(File(dir, "cmdline").readBytes())
            val name = nameOf(status) ?: cmd ?: "?"
            val mem = try {
                kbField(File(dir, "smaps_rollup").readText(), "Pss")
            } catch (_: Exception) {
                null
            } ?: kbField(status, "VmRSS") ?: 0L
            val ppid = status.lineSequence().firstOrNull { it.startsWith("PPid:") }?.substringAfter(':')?.trim()?.toIntOrNull() ?: 0
            cmd to Proc(pid, name, mem, stat?.first ?: 0L, stat?.second ?: 0L, ppid)
        }
    } catch (_: Exception) {
        null
    }

    /** The real uid in `/proc/<pid>/status`. */
    fun uidOf(status: String): Int? =
        status.lineSequence().firstOrNull { it.startsWith("Uid:") }?.substringAfter(':')?.trim()
            ?.split(Regex("\\s+"))?.firstOrNull()?.toIntOrNull()

    fun nameOf(status: String): String? =
        status.lineSequence().firstOrNull { it.startsWith("Name:") }?.substringAfter(':')?.trim()

    /** A `Key:   1234 kB` line's number. */
    fun kbField(text: String, key: String): Long? =
        text.lineSequence().firstOrNull { it.startsWith("$key:") }?.substringAfter(':')?.trim()
            ?.split(Regex("\\s+"))?.firstOrNull()?.toLongOrNull()

    /**
     * `/proc/<pid>/stat`: utime + stime (fields 14 and 15) and starttime
     * (22), counted after the name in parentheses, which may hold spaces.
     */
    fun parseStat(stat: String): Pair<Long, Long>? {
        val rest = stat.substringAfterLast(") ", "").split(' ')
        // rest[0] is field 3 (state).
        val utime = rest.getOrNull(11)?.toLongOrNull() ?: return null
        val stime = rest.getOrNull(12)?.toLongOrNull() ?: return null
        val start = rest.getOrNull(19)?.toLongOrNull() ?: return null
        return (utime + stime) to start
    }

    /** How a process is shown: the kernel keeps only a name's last 15 characters. */
    fun displayName(name: String): String = when {
        name.startsWith("libnb_run") -> "Nestbox supervisor"
        name.length >= 15 && '.' in name -> "…$name"
        else -> name
    }

    /** The command line's first word, without its folder. */
    fun cmdlineName(cmdline: ByteArray): String? {
        val first = cmdline.decodeToString().substringBefore('\u0000').trim()
        return first.substringAfterLast('/').takeIf { it.isNotEmpty() }
    }

    /**
     * The guest's share of the phone's CPU between two samples: 100 is
     * every core busy. Processes that ended in between are left out.
     */
    fun cpuPercent(before: Sample, after: Sample): Double? {
        val ms = after.atMs - before.atMs
        if (ms <= 0) return null
        val old = before.guest.associate { it.pid to it.cpuTicks }
        var ticks = 0L
        for (p in after.guest) {
            // A process new since `before` used all its time in between;
            // one that was there but not read then counts nothing.
            val base = old[p.pid] ?: if (p.startTicks * 1000 / clockTicks < before.atMs) p.cpuTicks else 0L
            ticks += p.cpuTicks - base
        }
        val busyMs = ticks.coerceAtLeast(0) * 1000.0 / clockTicks
        return (100.0 * busyMs / (ms * cpus)).coerceIn(0.0, 100.0)
    }
}
