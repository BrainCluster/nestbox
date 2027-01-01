package org.nestbox.app

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test
import org.junit.runner.RunWith
import java.io.ByteArrayInputStream
import java.io.File
import java.security.MessageDigest

/** Updates that must be refused before anything is stopped or installed. */
@RunWith(AndroidJUnit4::class)
class AppUpdateTest {
    private val context = InstrumentationRegistry.getInstrumentation().targetContext

    private fun run(bytes: ByteArray, sha: String = sha(bytes), size: Long = bytes.size.toLong()): AppUpdate.State {
        AppUpdate.reset(context)
        AppUpdate.start(context, Updates.Apk("", size, sha)) { ByteArrayInputStream(bytes) }
        val end = System.currentTimeMillis() + 60_000
        while (System.currentTimeMillis() < end) {
            val s = AppUpdate.state.value
            if (s is AppUpdate.State.Failed || s is AppUpdate.State.Idle) return s
            Thread.sleep(50)
        }
        return AppUpdate.state.value
    }

    private fun sha(b: ByteArray) = MessageDigest.getInstance("SHA-256").digest(b).joinToString("") { "%02x".format(it) }
    private fun failed(id: Int) = AppUpdate.State.Failed(Updates.Reason.Resource(id))

    @After
    fun nothingIsLeft() {
        AppUpdate.reset(context)
        assertFalse(File(context.cacheDir, "update").exists())
        assertEquals(0, context.packageManager.packageInstaller.mySessions.size)
    }

    @Test
    fun aDamagedDownload() {
        val b = ByteArray(300_000) { it.toByte() }
        assertEquals(failed(R.string.app_update_damaged), run(b, sha = "00".repeat(32)))
        assertEquals(failed(R.string.app_update_damaged), run(b, size = 299_999))
        assertEquals(failed(R.string.app_update_damaged), run(b, size = 300_001))
        assertEquals(failed(R.string.app_update_damaged), run(b)) // whole, but no APK
    }

    @Test
    fun aCancelledDownload() {
        AppUpdate.reset(context)
        // A server that never ends.
        val slow = object : java.io.InputStream() {
            override fun read(): Int = 0
            override fun read(b: ByteArray, off: Int, len: Int): Int {
                Thread.sleep(20)
                return 1000
            }
        }
        AppUpdate.start(context, Updates.Apk("", 1L shl 30, "")) { slow }
        Thread.sleep(300)
        assertEquals(true, AppUpdate.state.value is AppUpdate.State.Downloading)
        AppUpdate.cancel()
        Thread.sleep(500)
        assertEquals(AppUpdate.State.Idle, AppUpdate.state.value)
    }

    @Test
    fun theWrongApk() {
        val own = File(context.applicationInfo.sourceDir).readBytes()
        assertEquals(failed(R.string.app_update_not_newer), run(own))
        val test = File(InstrumentationRegistry.getInstrumentation().context.applicationInfo.sourceDir).readBytes()
        assertEquals(failed(R.string.app_update_other_app), run(test))
    }
}
