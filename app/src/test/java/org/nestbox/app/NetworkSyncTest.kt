package org.nestbox.app

import org.junit.Assert.assertEquals
import org.junit.Test

/** The line the guest reads (docs/specs/network.md section 11). */
class NetworkSyncTest {
    @Test
    fun meteredOrNot() {
        assertEquals("432902426637 0\n", NetworkSync.line(432902426637, notMetered = true))
        assertEquals("432902426637 1\n", NetworkSync.line(432902426637, notMetered = false))
    }

    @Test
    fun aNetworkIsNeverWrittenAsNone() {
        assertEquals("1 0\n", NetworkSync.line(0, notMetered = true))
        assertEquals("0 0\n", NetworkSync.OFFLINE)
    }
}
