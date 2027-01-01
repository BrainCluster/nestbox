package org.nestbox.app

import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertEquals
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.security.MessageDigest

/**
 * A whole update of this app, by hand: put a newer build into the app's
 * files and give its name as `update`; then answer Android. `delay`: seconds
 * before it starts, to start a virtual phone in. If you agree,
 * the app is replaced and the run ends as crashed; if you cancel, it passes.
 */
@RunWith(AndroidJUnit4::class)
class AppUpdateInstallTest {
    @Test
    fun update() {
        val name = InstrumentationRegistry.getArguments().getString("update")
        assumeTrue("no update given", name != null)
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val file = File(context.filesDir, name!!)
        val sha = file.inputStream().use { s ->
            val d = MessageDigest.getInstance("SHA-256")
            val b = ByteArray(1 shl 16)
            while (true) { val n = s.read(b); if (n < 0) break; d.update(b, 0, n) }
            d.digest().joinToString("") { "%02x".format(it) }
        }
        ActivityScenario.launch(MainActivity::class.java).use {
            Thread.sleep(1000L * (InstrumentationRegistry.getArguments().getString("delay")?.toLong() ?: 0))
            AppUpdate.start(context, Updates.Apk("", file.length(), sha)) { file.inputStream() }
            val end = System.currentTimeMillis() + 300_000
            while (AppUpdate.state.value.let { it is AppUpdate.State.Downloading || it is AppUpdate.State.Installing }) {
                check(System.currentTimeMillis() < end) { "no answer" }
                Thread.sleep(100)
            }
            assertEquals(AppUpdate.State.Idle, AppUpdate.state.value)
        }
    }
}
