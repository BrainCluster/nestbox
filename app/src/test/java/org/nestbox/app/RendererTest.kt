package org.nestbox.app

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class RendererTest {
    private fun fits(
        cpu: Boolean, angle: Boolean = false, started: Boolean = true,
        onCpu: Boolean = false, onAngle: Boolean = false, gpuFailed: Boolean = false, angleFailed: Boolean = false,
    ) = Renderer.fits(cpu, angle, started, onCpu, onAngle, gpuFailed, angleFailed)

    @Test
    fun aProcessKeepsItsRenderer() {
        assertTrue(fits(cpu = false, started = false))
        assertTrue(fits(cpu = true, started = false))
        assertTrue(fits(cpu = false, onCpu = false))
        assertTrue(fits(cpu = true, onCpu = true))
        // The GPU setting was changed since this process's first start.
        assertFalse(fits(cpu = false, onCpu = true))
        assertFalse(fits(cpu = true, onCpu = false))
        // A phone whose GPU cannot run it: no other slot would do better.
        assertTrue(fits(cpu = false, onCpu = true, gpuFailed = true))
    }

    @Test
    fun identifiesMaliByTheGlStrings() {
        assertTrue(Renderer.isMali("ARM Mali-G720-Immortalis MC12"))
        assertTrue(Renderer.isMali("ARM mali-g78"))
        assertFalse(Renderer.isMali("Qualcomm Adreno (TM) 650"))
        assertFalse(Renderer.isMali("ARM"))
        assertFalse(Renderer.isMali(""))
    }

    @Test
    fun aProcessKeepsItsDriver() {
        // Started on ANGLE and asked for ANGLE: stays.
        assertTrue(fits(cpu = false, angle = true, onAngle = true))
        // Started on the phone's GL driver and asked for it: stays.
        assertTrue(fits(cpu = false, angle = false, onAngle = false))
        // The ANGLE setting was changed since this process's first start.
        assertFalse(fits(cpu = false, angle = false, onAngle = true))
        assertFalse(fits(cpu = false, angle = true, onAngle = false))
        // The GPU failed entirely: no other slot would do better, whatever
        // the ANGLE setting says.
        assertTrue(fits(cpu = false, angle = true, onCpu = true, gpuFailed = true))
        assertTrue(fits(cpu = false, angle = false, onCpu = true, gpuFailed = true))
        // A renderer on the CPU, asked for the CPU: stays, whatever the ANGLE setting.
        assertTrue(fits(cpu = true, angle = true, onCpu = true, onAngle = false))
        // ANGLE was asked for but could not be used: the phone's driver runs
        // instead, and the next start must accept that instead of waiting for
        // another slot (no process can use ANGLE here).
        assertTrue(fits(cpu = false, angle = true, onAngle = false, angleFailed = true))
    }

    @Test
    fun angleLibrariesAreLookedForInTheAppsDirFirst() {
        val dirs = Renderer.angleDirs("/data/app/x/lib/arm64")
        assertEquals("/data/app/x/lib/arm64", dirs.first())
        assertEquals(listOf("/data/app/x/lib/arm64", "/system/lib64", "/system_ext/lib64",
            "/product/lib64", "/vendor/lib64", "/odm/lib64"), dirs)
        // An empty library directory (a unit test, not a phone) is skipped.
        assertFalse(Renderer.angleDirs("").contains(""))
    }

    @Test
    fun angleIsAskedForOnMaliWhileTheSettingIsOn() {
        // On a Mali GPU every guest asks for ANGLE while the per-phone setting
        // is on: on the Mali-G720 the phone's GL driver drew Android 4.4, 5.1,
        // 7.1 and 11 wrongly and ANGLE on Vulkan drew each of them correctly.
        assertTrue(Renderer.angleWanted(angleSetting = true, mali = true))
        // Other GPUs keep the phone's GL driver.
        assertFalse(Renderer.angleWanted(angleSetting = true, mali = false))
        // Virtual phones with ANGLE turned off keep the phone's GL driver.
        assertFalse(Renderer.angleWanted(angleSetting = false, mali = true))
        assertFalse(Renderer.angleWanted(angleSetting = false, mali = false))
    }

    /** Issue 21: only Android 9 answers glGetError itself; the others keep the driver's errors. */
    @Test
    fun onlyAndroid9HidesHostErrors() {
        assertEquals(listOf(28), (19..36).filter { Renderer.hidesHostErrors(it) })
        assertEquals((28..36).toList(), (19..36).filter { Renderer.knowsGles3(it) })
    }
}
