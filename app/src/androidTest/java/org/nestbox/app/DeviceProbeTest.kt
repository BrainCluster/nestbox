package org.nestbox.app

import android.util.Log
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/**
 * Card K6: the facts as this phone reports them to the app, with no root
 * or Shizuku. Changes nothing.
 */
@RunWith(AndroidJUnit4::class)
class DeviceProbeTest {
    @Test
    fun readsThisPhone() {
        val app = InstrumentationRegistry.getInstrumentation().targetContext
        val f = DeviceProbe.facts(app)
        Log.i("NestboxTest", "facts: $f")
        assertTrue(f.abis.toString(), DeviceChecks.HOST_ABI in f.abis)
        assertEquals(4096L, f.pageSize)
        assertTrue(f.freeBytes > 0)
        for (c in DeviceChecks.evaluate(f)) {
            val detail = app.getString(c.detailRes, *c.detailArgs.toTypedArray())
            Log.i("NestboxTest", "check: ${c.id} ${c.state} $detail")
        }
    }
}
