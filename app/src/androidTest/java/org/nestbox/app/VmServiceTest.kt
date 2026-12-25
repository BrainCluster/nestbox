package org.nestbox.app

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * Card K2: starts the real container `main` through the :vm process, waits
 * until its guest has booted, and stops it. Needs `nb.py guest setup`;
 * takes about a minute.
 */
@RunWith(AndroidJUnit4::class)
class VmServiceTest {
    private val app = InstrumentationRegistry.getInstrumentation().targetContext

    private fun awaitState(id: String, state: Int, seconds: Long) {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(seconds)
        while (System.nanoTime() < deadline) {
            if (VmClient.statusOf(id).state == state) return
            Thread.sleep(200)
        }
        throw AssertionError("$id not ${VmState.name(state)} after $seconds s: ${VmClient.slots.value}")
    }

    /**
     * Card Y7: who translates 32-bit code (arm32-translation.md section 3.8),
     * on both kinds of phone and with the setting.
     */
    @Test
    fun decidesWhenToTranslate32BitCode() {
        // Every APK has nb-a32 (nb.py build).
        assertTrue(Vm.canTranslate32(app))
        val dir = File(app.cacheDir, "translate32-test").apply { deleteRecursively(); mkdirs() }
        try {
            val only64 = Library.Settings()
            // A container without rom.json counts as arm64 alone: never.
            assertFalse(Vm.translate32(dir, canTranslate = true, host32 = false, settings = only64))
            File(dir, "rom.json").writeText(JSONObject().put("abis", JSONArray(listOf("arm64-v8a", "armeabi-v7a"))).toString())
            // 64-bit-only phone: always, if the APK has the translator.
            assertTrue(Vm.translate32(dir, canTranslate = true, host32 = false, settings = only64))
            assertFalse(Vm.translate32(dir, canTranslate = false, host32 = false, settings = only64))
            assertTrue(Vm.canRun32(canTranslate = true, host32 = false))
            assertFalse(Vm.canRun32(canTranslate = false, host32 = false))
            // A phone with 32-bit support: only with the setting.
            assertFalse(Vm.translate32(dir, canTranslate = true, host32 = true, settings = only64))
            assertTrue(Vm.translate32(dir, canTranslate = true, host32 = true, settings = Library.Settings(translate32 = true)))
            // The setting as saved in container.json is the default one.
            Library.writeContainerJson(dir, "t", "T", "nbox", Library.Screen.DEFAULT)
            Library.updateContainer(dir, "T", Library.Settings(translate32 = true), Library.Screen.DEFAULT)
            assertTrue(Vm.translate32(dir, canTranslate = true, host32 = true))
            File(dir, "rom.json").writeText(JSONObject().put("abis", JSONArray(listOf("arm64-v8a"))).toString())
            assertFalse(Vm.translate32(dir, canTranslate = true, host32 = true))
        } finally {
            dir.deleteRecursively()
        }
    }

    /**
     * The GPU setting counts at every start, although a slot's process keeps
     * the first renderer it loads (host-ipc.md section 2). The phone is the
     * argument `phone`: Android 8 or later, stopped.
     */
    @Test
    fun gpuSettingCountsAtEveryStart() {
        val id = InstrumentationRegistry.getArguments().getString("phone")
        assumeTrue("argument phone", id != null && Vm.isInstalled(app, id))
        id!!
        assumeTrue("Android 8 or later", Library.containerApi(Vm.containerDir(app, id)) >= 26)
        val ready = CountDownLatch(1)
        InstrumentationRegistry.getInstrumentation().runOnMainSync {
            VmClient.withService(app, 10_000) { ready.countDown() }
        }
        assertTrue(ready.await(15, TimeUnit.SECONDS))
        assumeTrue("$id stopped", VmClient.refresh(id).state == VmState.STOPPED)
        try {
            for (gpu in listOf(false, true, false, true)) {
                assertEquals(VmClient.Start.STARTED, VmClient.start(id, gpu))
                awaitState(id, VmState.RUNNING, 120)
                assertEquals("on the phone's GPU", gpu, VmClient.refresh(id).gpu)
                VmClient.stop(id)
                awaitState(id, VmState.STOPPED, 30)
            }
        } finally {
            if (VmClient.refresh(id).state != VmState.STOPPED) {
                VmClient.stop(id)
                awaitState(id, VmState.STOPPED, 30)
            }
        }
    }

    @Test
    fun startsAndStops() {
        assumeTrue("no guest system installed (nb.py guest setup)", Vm.isInstalled(app))
        val ready = CountDownLatch(1)
        InstrumentationRegistry.getInstrumentation().runOnMainSync {
            VmClient.withService(app, 10_000) { ready.countDown() }
        }
        assertTrue(ready.await(15, TimeUnit.SECONDS))
        val id = Vm.DEFAULT_CONTAINER
        if (VmClient.refresh(id).state != VmState.STOPPED) {
            VmClient.stop(id)
            awaitState(id, VmState.STOPPED, 30)
        }

        assertEquals(VmClient.Start.STARTED, VmClient.start(id, gpu = true))
        assertEquals(VmState.STARTING, VmClient.refresh(id).state)
        awaitState(id, VmState.RUNNING, 300)
        assertTrue(Vm.isRunning(app))

        VmClient.stop(id)
        awaitState(id, VmState.STOPPED, 30)
        val end = VmClient.refresh(id)
        assertNull(end.error)
        assertEquals(Vm.DEFAULT_CONTAINER, end.containerId)
        // The supervisor is gone with its guest.
        Thread.sleep(500)
        assertTrue(!Vm.isRunning(app))
    }
}
