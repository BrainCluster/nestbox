package org.nestbox.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class VmStatsTest {
    @Test
    fun status() {
        val status = "Name:\tsystem_server\nUmask:\t0077\nState:\tS (sleeping)\nUid:\t10234\t10234\t10234\t10234\n" +
            "VmRSS:\t  123456 kB\n"
        assertEquals(10234, VmStats.uidOf(status))
        assertEquals("system_server", VmStats.nameOf(status))
        assertEquals(123456L, VmStats.kbField(status, "VmRSS"))
        assertNull(VmStats.kbField(status, "Pss"))
        assertEquals(4321L, VmStats.kbField("7f000-8000 ---p 0 00:00 0 [rollup]\nRss:  9999 kB\nPss:   4321 kB\n", "Pss"))
    }

    @Test
    fun stat() {
        // The name may hold spaces and parentheses.
        val stat = "1234 (my (odd) app) S 1 1234 0 0 -1 4194560 100 0 0 0 250 75 0 0 20 0 12 0 98765 1000 200 18446744073709551615"
        assertEquals(325L to 98765L, VmStats.parseStat(stat))
        assertNull(VmStats.parseStat("garbage"))
    }

    @Test
    fun cmdline() {
        assertEquals("com.rovio.angrybirds", VmStats.cmdlineName("com.rovio.angrybirds\u0000".toByteArray()))
        assertEquals("surfaceflinger", VmStats.cmdlineName("/system/bin/surfaceflinger\u0000--x\u0000".toByteArray()))
        assertNull(VmStats.cmdlineName(ByteArray(0)))
    }

    private fun proc(pid: Int, ticks: Long, startTicks: Long = 0, kb: Long = 1000) =
        VmStats.Proc(pid, "p$pid", kb, ticks, startTicks)

    @Test
    fun cpu() {
        val hz = VmStats.clockTicks
        val before = VmStats.Sample(10_000, listOf(proc(1, 100), proc(2, 50)), null, 0, 0)
        // One second later: process 1 used half a second, 2 ended, 3 is new
        // (started after `before`) and used a quarter.
        val after = VmStats.Sample(
            11_000,
            listOf(proc(1, 100 + hz / 2), proc(3, hz / 4, startTicks = 10_500 * hz / 1000)),
            null, 0, 0,
        )
        val expected = 100.0 * 0.75 / VmStats.cpus
        assertEquals(expected, VmStats.cpuPercent(before, after)!!, 0.5)
        assertNull(VmStats.cpuPercent(after, after))
    }

    @Test
    fun sampleSums() {
        val hz = VmStats.clockTicks
        val s = VmStats.Sample(
            60_000,
            listOf(proc(1, 0, startTicks = 30 * hz, kb = 500), proc(2, 0, startTicks = 40 * hz, kb = 2000)),
            null, 0, 0,
        )
        assertEquals(2500L, s.guestMemKb)
        assertEquals(30_000L, s.uptimeMs())
        assertEquals(listOf(2), s.top(1).map { it.pid })
    }

    @Test
    fun names() {
        assertEquals("system_server", VmStats.displayName("system_server"))
        assertEquals("…ndroid.launcher", VmStats.displayName("ndroid.launcher"))
        assertEquals("Nestbox supervisor", VmStats.displayName("libnb_run.so"))
    }

    @Test
    fun durations() {
        assertEquals("45 s", formatDuration(45_000))
        assertEquals("12 min", formatDuration(12 * 60_000L + 5_000))
        assertEquals("2 h 5 min", formatDuration((2 * 3600 + 5 * 60) * 1000L))
    }

    @Test
    fun aPhonesProcessesAreThoseUnderItsSlot() {
        fun p(pid: Int, ppid: Int) = VmStats.Proc(pid, "p$pid", 1, 0, 0, ppid)
        // Slot 100's supervisor 101 with init 102 and its child 103; slot
        // 200's supervisor 201 with init 202; 300 is the home screen.
        val all = listOf(p(101, 100), p(102, 101), p(103, 102), p(201, 200), p(202, 201), p(301, 300))
        assertEquals(listOf(101, 102, 103), VmStats.descendants(all, 100).map { it.pid }.sorted())
        assertEquals(listOf(201, 202), VmStats.descendants(all, 200).map { it.pid }.sorted())
        assertEquals(emptyList<Int>(), VmStats.descendants(all, 999).map { it.pid })
    }
}
