package org.nestbox.app

import android.content.Context
import java.io.File
import java.util.concurrent.TimeUnit

/**
 * Runs a program inside the running guest (`nb-run run` without `--boot`,
 * which joins the guest whose supervisor is up). It runs as guest root,
 * with the guest's binder, so framework commands such as `pm` work.
 */
object GuestShell {
    class Result(val exitCode: Int, val output: String)

    /** What every `nb-run` process needs in its environment. */
    fun environment(context: Context, env: MutableMap<String, String>) {
        env["NB_NATIVE_DIR"] = context.applicationInfo.nativeLibraryDir
        env["NB_DATA_DIR"] = context.filesDir.absolutePath
        GuestFiles.sharedDir(context)?.let { env["NB_SHARED_DIR"] = it.absolutePath }
    }

    /** The `nb-run` process for [args], with the environment it needs. */
    fun builder(context: Context, args: List<String>): ProcessBuilder {
        val nativeDir = context.applicationInfo.nativeLibraryDir
        val pb = ProcessBuilder(listOf("$nativeDir/libnb_run.so") + args).directory(context.filesDir)
        environment(context, pb.environment())
        return pb
    }

    /**
     * Runs [command] (guest path first) in the guest and waits up to
     * [timeoutSeconds]. Blocks: call it off the main thread.
     */
    fun run(
        context: Context,
        command: List<String>,
        timeoutSeconds: Long = 120,
        containerId: String = Vm.DEFAULT_CONTAINER,
    ): Result {
        val dir = Vm.containerDir(context, containerId)
        val out = File.createTempFile("guest-", ".out", context.cacheDir)
        try {
            val p = builder(context, listOf("run", dir.absolutePath, "--") + command)
                .redirectErrorStream(true)
                .redirectOutput(out)
                .start()
            if (!p.waitFor(timeoutSeconds, TimeUnit.SECONDS)) {
                p.destroyForcibly()
                return Result(-1, out.readText() + "\n(timed out after $timeoutSeconds s)")
            }
            return Result(p.exitValue(), out.readText())
        } finally {
            out.delete()
        }
    }
}
