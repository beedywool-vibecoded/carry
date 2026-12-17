package casa.mignon.carry

import casa.mignon.carry.storage.Item
import casa.mignon.carry.storage.Source
import casa.mignon.carry.storage.StaleException
import casa.mignon.carry.storage.Storage
import casa.mignon.carry.storage.StorageKind
import casa.mignon.carry.storage.Tagged
import java.io.File
import java.io.OutputStream
import java.nio.file.Files

/** The repo's shared files (spec/, presets/), found upwards from wherever Gradle runs the tests. */
fun repoFile(rel: String): File {
    var d: File? = File("").absoluteFile
    while (d != null) {
        val f = File(d, rel)
        if (f.exists()) return f
        d = d.parentFile
    }
    error("$rel not found above ${File("").absolutePath}")
}

fun tempDir(): File = Files.createTempDirectory("carry-test").toFile().also { it.deleteOnExit() }

/**
 * The storage in memory: files by path, folders implied by them, a token per write. [beforeWrite]
 * lets a test play another device writing state.json between a read and the conditional write.
 */
class MemoryStorage(override val kind: StorageKind = StorageKind.NEXTCLOUD) : Storage {
    val files = sortedMapOf<String, ByteArray>()
    private val tokens = HashMap<String, Int>()
    private var counter = 0
    var beforeWrite: ((String) -> Unit)? = null
    var writes = 0

    fun text(path: String) = files[path]?.let { String(it) }
    fun put(path: String, text: String) {
        files[path] = text.toByteArray()
        tokens[path] = ++counter
    }

    override fun download(path: String, out: OutputStream): Boolean {
        val b = files[path] ?: return false
        out.write(b)
        return true
    }

    override fun upload(path: String, source: Source) {
        uploads += path
        files[path] = source.open().use { it.readBytes() }
        tokens[path] = ++counter
    }

    override fun readBytes(path: String): Tagged? = files[path]?.let { Tagged(it.copyOf(), tokens[path].toString()) }

    override fun writeBytes(path: String, bytes: ByteArray, token: String?) {
        beforeWrite?.invoke(path)
        val current = if (files.containsKey(path)) tokens[path].toString() else null
        if (current != token) throw StaleException()
        writes++
        files[path] = bytes.copyOf()
        tokens[path] = ++counter
    }

    /** Every upload and move by destination path, to check nothing is done twice in a run */
    val uploads = ArrayList<String>()
    val moves = ArrayList<String>()

    /** Plays another device's whole run right before this one moves a file away. */
    var beforeMove: (() -> Unit)? = null

    override fun move(from: String, to: String): Boolean {
        beforeMove?.let { beforeMove = null; it() }
        val b = files.remove(from) ?: return false
        moves += from
        files[to] = b
        tokens[to] = ++counter
        return true
    }

    override fun copy(from: String, to: String) {
        files[to] = files[from]?.copyOf() ?: error("missing $from")
        tokens[to] = ++counter
    }

    override fun delete(path: String) {
        files.keys.removeIf { it == path || it.startsWith("$path/") }
    }

    override fun list(path: String): List<Item>? {
        val prefix = if (path.isEmpty()) "" else "$path/"
        val under = files.filterKeys { it.startsWith(prefix) }
        if (under.isEmpty()) return null
        val out = LinkedHashMap<String, Item>()
        for ((k, v) in under) {
            val rest = k.removePrefix(prefix)
            val name = rest.substringBefore('/')
            out[name] = if ('/' in rest) Item(name, true, 0) else Item(name, false, v.size.toLong())
        }
        return out.values.toList()
    }

    override fun stat(path: String): Item? {
        files[path]?.let { return Item(path.substringAfterLast('/'), false, it.size.toLong()) }
        return if (files.keys.any { it.startsWith("$path/") }) Item(path.substringAfterLast('/'), true, 0) else null
    }

    override fun version(path: String): String? = if (files.containsKey(path)) tokens[path].toString() else null

    override fun account() = "test@memory"
}
