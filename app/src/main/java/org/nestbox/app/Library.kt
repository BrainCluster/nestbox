package org.nestbox.app

import org.json.JSONObject
import java.io.File
import java.nio.file.FileVisitResult
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.SimpleFileVisitor
import java.nio.file.attribute.BasicFileAttributes

/**
 * The ROMs and containers in the app's data (cards K4, K5,
 * docs/specs/container-layout.md section 1). Reads only; the `:vm`
 * process's jobs ([VmJobs]) change them.
 */
object Library {
    data class Rom(
        val id: String,
        val name: String,
        val androidApi: Int,
        /** Signed by the project key; false: the user accepted it unsigned. */
        val verified: Boolean,
        val bytes: Long,
    )

    data class Container(
        val id: String,
        val name: String,
        /** The ROM it was made from; null for one made by `nb.py guest setup`. */
        val romId: String?,
        val created: Long,
    )

    fun romsDir(filesDir: File) = File(filesDir, "roms")

    fun containersDir(filesDir: File) = File(filesDir, "containers")

    fun roms(filesDir: File): List<Rom> =
        (romsDir(filesDir).listFiles() ?: emptyArray())
            .filter { it.isDirectory && !it.name.startsWith(".") }
            .mapNotNull { dir ->
                try {
                    val j = JSONObject(File(dir, "rom.json").readText())
                    Rom(
                        id = dir.name,
                        name = j.optString("name", dir.name),
                        androidApi = j.optInt("android_api"),
                        verified = File(dir, "rom.json.minisig").exists() && !File(dir, "UNVERIFIED").exists(),
                        bytes = File(dir, "rootfs.tar.zst").length(),
                    )
                } catch (_: Exception) {
                    null
                }
            }
            .sortedBy { it.name.lowercase() }

    fun containers(filesDir: File): List<Container> =
        (containersDir(filesDir).listFiles() ?: emptyArray())
            .filter { it.isDirectory && File(it, "root/system/build.prop").exists() }
            .map { dir ->
                val f = File(dir, "container.json")
                val j = try {
                    if (f.exists()) JSONObject(f.readText()) else null
                } catch (_: Exception) {
                    null
                }
                Container(
                    id = dir.name,
                    name = j?.optString("name")?.takeIf { it.isNotEmpty() }
                        ?: if (dir.name == Vm.DEFAULT_CONTAINER) "Main (development)" else dir.name,
                    romId = j?.optString("rom")?.takeIf { it.isNotEmpty() },
                    created = j?.optLong("created") ?: dir.lastModified(),
                )
            }
            .sortedBy { it.created }

    /** Writes `container.json` (container-layout.md section 2). */
    fun writeContainerJson(dir: File, id: String, name: String, romId: String, width: Int, height: Int, dpi: Int) {
        val j = JSONObject()
            .put("version", 1)
            .put("id", id)
            .put("name", name)
            .put("rom", romId)
            .put("created", System.currentTimeMillis())
            .put("root_path", File(dir, "root").absolutePath)
            .put("display", JSONObject().put("width", width).put("height", height).put("dpi", dpi))
        val tmp = File(dir, "container.json.tmp")
        tmp.writeText(j.toString(2) + "\n")
        if (!tmp.renameTo(File(dir, "container.json"))) throw IllegalStateException("cannot write container.json")
    }

    /**
     * A container id for [name]: lower case letters, digits and dashes, at
     * most 32 characters, not in [taken] (container-layout.md section 1).
     */
    fun newId(name: String, taken: Set<String>): String {
        val base = name.lowercase()
            .map { if (it in 'a'..'z' || it in '0'..'9') it else '-' }
            .joinToString("")
            .split('-').filter { it.isNotEmpty() }.joinToString("-")
            .take(24)
            .trimEnd('-')
            .ifEmpty { "vm" }
        if (base !in taken) return base
        var n = 2
        while ("$base-$n" in taken) n++
        return "$base-$n"
    }

    /**
     * Bytes a tree takes, without following symlinks (a container links to
     * the phone's shared folder). Slow for a big tree: call off the main
     * thread.
     */
    fun treeBytes(dir: File): Long {
        var total = 0L
        try {
            Files.walkFileTree(dir.toPath(), object : SimpleFileVisitor<Path>() {
                override fun visitFile(file: Path, attrs: BasicFileAttributes): FileVisitResult {
                    if (attrs.isRegularFile) total += attrs.size()
                    return FileVisitResult.CONTINUE
                }

                override fun visitFileFailed(file: Path, exc: java.io.IOException): FileVisitResult =
                    FileVisitResult.CONTINUE
            })
        } catch (_: Exception) {
        }
        return total
    }
}
