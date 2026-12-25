package org.nestbox.app

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class RendererTest {
    private fun fits(cpu: Boolean, started: Boolean = true, onCpu: Boolean = false, gpuFailed: Boolean = false) =
        Renderer.fits(cpu, started, onCpu, gpuFailed)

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
}
