package org.nestbox.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class LocationBridgeTest {
    @Test
    fun android12UsesTheFusedProviderAlone() {
        val all = listOf("gps", "network", "fused")
        assertEquals(listOf("fused"), providersToListen(31, all))
        // Before Android 12 the fused provider name was not the system's.
        assertEquals(all, providersToListen(30, all))
    }

    @Test
    fun withoutAFusedProviderAllAreUsed() {
        val all = listOf("gps", "network")
        assertEquals(all, providersToListen(33, all))
    }

    @Test
    fun anOldFixDoesNotReplaceANewerOne() {
        assertFalse(isBetterLocation(1_000L, 5f, "gps", 10_000L, 5f, "gps"))
        assertFalse(isBetterLocation(1_000L, 5f, "gps", 1_000L + 2 * 60_000L + 1, 5f, "gps"))
    }

    @Test
    fun aFixOverTwoMinutesNewerWins() {
        assertTrue(isBetterLocation(2 * 60_000L + 1, 100f, "network", 0L, 5f, "gps"))
    }

    @Test
    fun aMoreAccurateFixWins() {
        assertTrue(isBetterLocation(9_000L, 3f, "gps", 10_000L, 5f, "network"))
        assertFalse(isBetterLocation(9_000L, 8f, "network", 10_000L, 5f, "gps"))
    }

    @Test
    fun aNewerFixOfTheSameAccuracyWins() {
        assertTrue(isBetterLocation(11_000L, 5f, "gps", 10_000L, 5f, "gps"))
    }

    @Test
    fun aCoarseNetworkFixDoesNotReplaceAGoodGpsFix() {
        assertFalse(isBetterLocation(11_000L, 50f, "network", 10_000L, 5f, "gps"))
        assertFalse(isBetterLocation(11_000L, 6f, "network", 10_000L, 5f, "gps"))
    }

    @Test
    fun theSameProviderMayGetA200MetreWorseNewerFix() {
        assertTrue(isBetterLocation(11_000L, 205f, "gps", 10_000L, 5f, "gps"))
        assertFalse(isBetterLocation(11_000L, 206f, "gps", 10_000L, 5f, "gps"))
    }
}
