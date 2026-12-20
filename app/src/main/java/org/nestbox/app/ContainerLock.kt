package org.nestbox.app

import android.content.Context
import java.io.File
import java.io.IOException
import java.io.RandomAccessFile
import java.nio.channels.FileChannel
import java.nio.channels.FileLock
import java.nio.channels.OverlappingFileLockException

/**
 * Which virtual phones are in use, across the app's processes (card P5): a
 * slot holds its phone's lock while the phone runs, and deleting a phone
 * holds it while it deletes, so a phone never runs twice or while it is
 * being deleted. A file lock (`fcntl`), which the kernel lets go of when
 * the process dies.
 *
 * Such a lock is also let go of when the same process closes any other
 * descriptor of the file, so this process never opens the file of a phone
 * it holds: [held] answers for those.
 */
object ContainerLock {
    private val held = HashMap<String, Pair<FileChannel, FileLock>>()

    private fun file(context: Context, id: String) = File(context.filesDir, "locks/$id.lock")

    /** Takes [id]'s lock; false if a process (this one too) holds it. */
    @Synchronized
    fun acquire(context: Context, id: String): Boolean {
        if (id in held) return false
        val f = file(context, id)
        f.parentFile?.mkdirs()
        val channel = try {
            RandomAccessFile(f, "rw").channel
        } catch (e: IOException) {
            return false
        }
        val lock = try {
            channel.tryLock()
        } catch (_: OverlappingFileLockException) {
            null
        } catch (_: IOException) {
            null
        }
        if (lock == null) {
            channel.close()
            return false
        }
        held[id] = channel to lock
        return true
    }

    @Synchronized
    fun release(id: String) {
        val (channel, lock) = held.remove(id) ?: return
        try {
            lock.release()
            channel.close()
        } catch (_: IOException) {
        }
    }

    /** True if a process, this one included, holds [id]'s lock. */
    @Synchronized
    fun inUse(context: Context, id: String): Boolean {
        if (id in held) return true
        val f = file(context, id)
        if (!f.exists()) return false
        return try {
            RandomAccessFile(f, "rw").channel.use { c ->
                val l = c.tryLock() ?: return true
                l.release()
                false
            }
        } catch (_: OverlappingFileLockException) {
            true
        } catch (_: IOException) {
            false
        }
    }
}
