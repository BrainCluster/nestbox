package org.nestbox.app

import android.os.ParcelFileDescriptor
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * Card R3 against card K5: imports a ROM package through the app's own
 * path (VmClient.importRom, the job in :vm, `nb-run rom import`). The
 * package is put into the app's files by `nb.py rom test`, which passes its
 * file name and ROM id as the arguments `rom_file` and `rom_id`; without
 * them the test is skipped. The ROM must not be installed yet.
 */
@RunWith(AndroidJUnit4::class)
class RomImportTest {
    private val app = InstrumentationRegistry.getInstrumentation().targetContext
    private val args = InstrumentationRegistry.getArguments()

    private fun awaitJobEnd(seconds: Long): VmClient.Job {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(seconds)
        Thread.sleep(300)
        while (System.nanoTime() < deadline) {
            val j = VmClient.job.value
            if (j.state != VmJobs.RUNNING) return j
            Thread.sleep(200)
        }
        throw AssertionError("job still running after $seconds s: ${VmClient.job.value}")
    }

    @Test
    fun importsSignedPackage() {
        val name = args.getString("rom_file")
        val id = args.getString("rom_id")
        assumeTrue("no package given (nb.py rom test)", name != null && id != null)
        val pkg = File(app.filesDir, name!!)
        assertTrue("$pkg missing", pkg.exists())
        // Installed already: only a later build of it may replace it (card R8).
        val version = args.getString("rom_version")?.takeIf { it.isNotEmpty() }
        Library.roms(app.filesDir).firstOrNull { it.id == id }?.let { old ->
            assertTrue(
                "ROM $id ${old.buildVersion} is already installed, and the package's build $version is not later",
                version != null && old.buildVersion != null && Updates.newer(version, old.buildVersion),
            )
            println("nb: updating $id from ${old.buildVersion} to $version")
        }
        val ready = CountDownLatch(1)
        InstrumentationRegistry.getInstrumentation().runOnMainSync {
            VmClient.withService(app, 10_000) { ready.countDown() }
        }
        assertTrue(ready.await(15, TimeUnit.SECONDS))

        val started = System.nanoTime()
        val pfd = ParcelFileDescriptor.open(pkg, ParcelFileDescriptor.MODE_READ_ONLY)
        // Signed: no confirmation needed, so not allowUnsigned.
        assertTrue(VmClient.importRom(pfd, pkg.length(), false))
        val job = awaitJobEnd(600)
        val seconds = (System.nanoTime() - started) / 1e9
        println("nb: imported ${pkg.length() shr 20} MiB in %.1f s: ${job.message}".format(seconds))
        assertEquals(job.message, VmJobs.DONE, job.state)

        val rom = Library.roms(app.filesDir).firstOrNull { it.id == id }
        assertNotNull("ROM $id listed after the import", rom)
        assertTrue("signed by the project key", rom!!.verified)
        if (version != null) assertEquals("the package's build", version, rom.buildVersion)
        assertTrue(File(Library.romsDir(app.filesDir), "$id/rootfs.tar.zst").exists())
    }
}
