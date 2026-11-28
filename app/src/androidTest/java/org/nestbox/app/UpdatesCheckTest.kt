package org.nestbox.app

import android.util.Log
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/**
 * The update check against GitHub itself (card R8): needs the phone to be
 * online. Before the first release it finds none; afterwards it finds the
 * latest, and its ROM.
 */
@RunWith(AndroidJUnit4::class)
class UpdatesCheckTest {
    @Test
    fun asksGitHub() {
        val r = Updates.check("0.0.0", null)
        Log.i("UpdatesCheckTest", "result: $r")
        assertTrue("$r", r is Updates.Result.NoRelease || r is Updates.Result.Found)
        if (r is Updates.Result.Found) {
            assertTrue("$r", r.appUpdate)
            assertTrue("a release without its ROM: $r", r.romUpdate && r.romVersion != null)
        }
    }
}
