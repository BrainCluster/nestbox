package org.nestbox.app

import android.content.Context
import android.os.ParcelFileDescriptor
import android.util.Log
import org.nestbox.app.ipc.JobStatus
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.net.HttpURLConnection
import java.net.URL
import kotlin.concurrent.thread

/**
 * Long jobs of the `:vm` process (cards K4, K5; host-ipc.md section 4.1):
 * importing ROMs, making and deleting containers. One at a time, on a
 * thread of its own, while [VmService] keeps the process in the foreground
 * (a background app gets frozen, and its child processes with it). The
 * work itself is `nb-run`: `rom import`, `extract`, `delete`.
 */
class VmJobs(
    private val context: Context,
    /** Called on every change, from the job's thread. */
    private val publish: (JobStatus) -> Unit,
    /** True while a virtual phone runs, so that it is not deleted ([ContainerLock]). */
    private val inUse: (String) -> Boolean = { ContainerLock.inUse(context, it) },
) {
    companion object {
        const val NONE = 0
        const val IMPORT_ROM = 1
        const val CREATE_CONTAINER = 2
        const val DELETE_CONTAINER = 3
        const val DELETE_ROM = 4

        const val IDLE = 0
        const val RUNNING = 1
        const val DONE = 2
        const val FAILED = 3
        const val NEEDS_CONFIRMATION = 4

        private const val TAG = "NestboxJobs"
    }

    private val lock = Any()
    private var status = JobStatus()

    fun status(): JobStatus = synchronized(lock) { copy(status) }

    val busy: Boolean get() = synchronized(lock) { status.state == RUNNING }

    private fun copy(s: JobStatus) = JobStatus().apply {
        kind = s.kind
        state = s.state
        target = s.target
        done = s.done
        total = s.total
        message = s.message
    }

    private fun update(f: JobStatus.() -> Unit) {
        val snapshot = synchronized(lock) {
            status.f()
            copy(status)
        }
        publish(snapshot)
    }

    /** Starts [work] as a job of [kind] unless one runs. */
    private fun launch(kind: Int, target: String?, work: () -> Unit): Boolean {
        synchronized(lock) {
            if (status.state == RUNNING) return false
            status = JobStatus().apply {
                this.kind = kind
                this.state = RUNNING
                this.target = target
            }
        }
        publish(status())
        thread(name = "nb-job") {
            try {
                work()
            } catch (e: Exception) {
                Log.e(TAG, "job failed", e)
                update { state = FAILED; message = e.message ?: e.toString() }
            }
            synchronized(lock) {
                if (status.state == RUNNING) status.state = DONE
            }
            publish(status())
        }
        return true
    }

    private val filesDir get() = context.filesDir

    private fun nbRun(vararg args: String): ProcessBuilder =
        GuestShell.builder(context, args.toList()).redirectErrorStream(true)

    /** The `nb-run: ...` line of a failed command, or its last line. */
    private fun failure(lines: List<String>): String =
        (lines.lastOrNull { it.startsWith("nb-run: ") }?.removePrefix("nb-run: ") ?: lines.lastOrNull()
            ?: context.getString(R.string.job_failed))
            .replaceFirstChar { it.uppercase() }

    fun importRom(pfd: ParcelFileDescriptor, allowUnsigned: Boolean): Boolean =
        launch(IMPORT_ROM, null) {
            ParcelFileDescriptor.AutoCloseInputStream(pfd).use { import(it, allowUnsigned) }
        }

    fun downloadRom(url: String, allowUnsigned: Boolean): Boolean {
        val u = try {
            URL(url)
        } catch (_: Exception) {
            return false
        }
        if (u.protocol != "https") return false
        return launch(IMPORT_ROM, null) {
            val c = u.openConnection() as HttpURLConnection
            c.connectTimeout = 20_000
            c.readTimeout = 60_000
            try {
                if (c.responseCode != 200) throw IOException(context.getString(R.string.job_server_answered, c.responseCode, c.responseMessage.orEmpty()))
                c.inputStream.use { import(it, allowUnsigned) }
            } finally {
                c.disconnect()
            }
        }
    }

    /** `nb-run rom import -`, fed from [src]. */
    private fun import(src: InputStream, allowUnsigned: Boolean) {
        val args = mutableListOf("rom", "import", "-", Library.romsDir(filesDir).absolutePath)
        if (allowUnsigned) args += "--allow-unsigned"
        val p = nbRun(*args.toTypedArray()).start()
        val feeder = thread(name = "nb-job-feed") {
            try {
                p.outputStream.use { out -> src.copyTo(out, 1 shl 20) }
            } catch (_: IOException) {
                // nb-run stopped reading: refused early (unsigned, bad
                // signature) or failed; its exit status says which.
            }
        }
        val lines = ArrayList<String>()
        p.inputStream.bufferedReader().forEachLine { line ->
            val parts = line.split(' ')
            if (parts[0] == "progress" && parts.size == 3) {
                update { done = parts[1].toLongOrNull() ?: 0; total = parts[2].toLongOrNull() ?: 0 }
            } else {
                lines += line
                if (parts[0] == "imported" && parts.size >= 2) update { target = parts[1] }
            }
        }
        val code = p.waitFor()
        feeder.join(5000)
        when (code) {
            0 -> {
                val unverified = lines.any { it.startsWith("imported ") && it.endsWith(" unverified") }
                val id = synchronized(lock) { status.target }
                val name = Library.roms(filesDir).firstOrNull { it.id == id }?.name ?: id
                update {
                    state = DONE
                    message = if (unverified) context.getString(R.string.job_imported_unverified, name)
                    else context.getString(R.string.job_imported, name)
                }
            }
            2 -> update {
                state = NEEDS_CONFIRMATION
                message = context.getString(R.string.job_unsigned)
            }
            else -> update { state = FAILED; message = failure(lines) }
        }
    }

    fun createContainer(romId: String, name: String, screen: Library.Screen): Boolean {
        if (!screen.isValid) return false
        val rom = Library.roms(filesDir).firstOrNull { it.id == romId } ?: return false
        val display = name.trim().ifEmpty { rom.name }
        val taken = (Library.containersDir(filesDir).list() ?: emptyArray()).toSet()
        val id = Library.newId(display, taken)
        return launch(CREATE_CONTAINER, id) {
            val dir = File(Library.containersDir(filesDir), id)
            val romDir = File(Library.romsDir(filesDir), romId)
            val rootfs = File(romDir, "rootfs.tar.zst")
            // The phone keeps a copy of its ROM's manifest, whose profile
            // the boot reads (card E0): an updated ROM does not change it.
            val p = nbRun(
                "extract", rootfs.absolutePath, dir.absolutePath,
                "--rom", File(romDir, "rom.json").absolutePath,
            ).start()
            val lines = p.inputStream.bufferedReader().readLines()
            if (p.waitFor() != 0) {
                // Leave nothing half made behind.
                nbRun("delete", dir.absolutePath).start().waitFor()
                update { state = FAILED; message = failure(lines) }
                return@launch
            }
            Library.writeContainerJson(dir, id, display, romId, screen)
            update { state = DONE; message = context.getString(R.string.job_created, display) }
        }
    }

    fun deleteContainer(id: String): Boolean {
        if (!Regex("[a-z0-9][a-z0-9-]{0,31}").matches(id)) return false
        if (inUse(id)) return false
        val dir = File(Library.containersDir(filesDir), id)
        if (!dir.isDirectory) return false
        val name = Library.containers(filesDir).firstOrNull { it.id == id }?.name ?: id
        // Held while it is deleted: no slot starts it meanwhile.
        if (!ContainerLock.acquire(context, id)) return false
        val started = launch(DELETE_CONTAINER, id) {
            try {
                delete(dir, context.getString(R.string.job_deleted, name))
            } finally {
                ContainerLock.release(id)
            }
        }
        if (!started) ContainerLock.release(id)
        return started
    }

    fun deleteRom(id: String): Boolean {
        if (!Regex("[a-z0-9][a-z0-9-]{0,31}").matches(id)) return false
        val dir = File(Library.romsDir(filesDir), id)
        if (!dir.isDirectory) return false
        val name = Library.roms(filesDir).firstOrNull { it.id == id }?.name ?: id
        return launch(DELETE_ROM, id) { delete(dir, context.getString(R.string.job_deleted, name)) }
    }

    /** `nb-run delete`: removes links, never what they point to (rmtree.rs). */
    private fun delete(dir: File, done: String) {
        val p = nbRun("delete", dir.absolutePath).start()
        val lines = p.inputStream.bufferedReader().readLines()
        if (p.waitFor() == 0) {
            update { state = DONE; message = done }
        } else {
            update { state = FAILED; message = failure(lines) }
        }
    }
}
