package org.nestbox.app.adb

import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Test

/** Discovery restarted after pairing has to keep the failure reason on screen. */
class PairStateTest {
    @Test
    fun aFailureAfterPairingStaysVisibleWhenDiscoveryRestarts() {
        val failed = PairState.Failed("Could not connect. Keep Wireless debugging on and try again.")
        assertSame(failed, discoveryStartState(failed))
    }

    @Test
    fun aFreshDiscoveryIsSearching() {
        assertEquals(PairState.Searching, discoveryStartState(PairState.Idle))
        assertEquals(PairState.Searching, discoveryStartState(PairState.Searching))
        assertEquals(PairState.Searching, discoveryStartState(PairState.Ready("127.0.0.1", 1)))
        assertEquals(PairState.Searching, discoveryStartState(PairState.Done))
    }
}
