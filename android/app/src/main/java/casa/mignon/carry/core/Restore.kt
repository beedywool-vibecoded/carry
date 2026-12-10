package casa.mignon.carry.core

import casa.mignon.carry.storage.StaleException
import casa.mignon.carry.storage.Storage
import java.io.OutputStream
import java.security.DigestOutputStream
import java.security.MessageDigest

/**
 * Restoring a version (docs/sync.md, "Restoring a version"): the current files it replaces go into a
 * new version (reason `restored`), the version's files are copied back to `files/` with
 * `modified` = now and `by` = this device. The next normal run downloads them. The version restored
 * stays.
 */
class Restore(
    private val storage: Storage,
    private val device: String,
    private val keepVersions: Int,
    private val clock: () -> Long = System::currentTimeMillis,
    private val progress: (done: Int, total: Int) -> Unit = { _, _ -> },
) {
    fun restore(id: String, versionId: String): SyncState {
        repeat(StateStore.ATTEMPTS) {
            try {
                return attempt(id, versionId)
            } catch (_: StaleException) {
                // A run elsewhere wrote state.json meanwhile: restore on top of what it wrote
            }
        }
        throw CarryException(ErrorCode.IO, "Another device kept changing this sync. Try again.")
    }

    private fun attempt(id: String, versionId: String): SyncState {
        val (state, token) = StateStore.readState(storage, id)
        val source = state.versions.firstOrNull { it.id == versionId }
            ?: throw CarryException(ErrorCode.IO, "This version is no longer kept.")
        val now = clock()
        val newId = Ids.freshVersion(now, device, state.versions.map { it.id })
        val files = LinkedHashMap(state.files)
        val replaced = ArrayList<String>()
        var replacedSize = 0L
        val paths = source.files.filter { SafePath.ok(it) }
        progress(0, paths.size)
        for ((i, p) in paths.withIndex()) {
            val from = Layout.versionFile(id, versionId, p)
            // The version's files carry no hash in state.json: read it once to know what it holds
            val (hash, size) = digest { out -> storage.download(from, out) } ?: continue
            val current = state.files[p]
            if (current != null && current.live && storage.move(Layout.file(id, p), Layout.versionFile(id, newId, p))) {
                replaced += p
                replacedSize += current.size
            }
            storage.copy(from, Layout.file(id, p))
            files[p] = FileEntry(hash, size, now, device, false)
            progress(i + 1, paths.size)
        }
        var versions = state.versions
        val dropped = ArrayList<VersionEntry>()
        if (replaced.isNotEmpty()) {
            versions = versions + VersionEntry(newId, now, device, Reason.RESTORED, replaced, replacedSize)
            // Never drop the version being restored, even when it is the oldest
            if (keepVersions > 0 && versions.size > keepVersions) {
                dropped += versions.filter { it.id != versionId }.sortedBy { it.at }.take(versions.size - keepVersions)
            }
            versions = versions - dropped.toSet()
        }
        val result = state.with(rev = state.rev + 1, files = files, versions = versions)
        storage.writeText(Layout.state(id), result.text(), token)
        for (v in dropped) runCatching { storage.delete(Layout.versionDir(id, v.id)) }
        return result
    }

    private fun digest(body: (OutputStream) -> Boolean): Pair<String, Long>? {
        val md = MessageDigest.getInstance("SHA-256")
        var size = 0L
        val sink = object : OutputStream() {
            override fun write(b: Int) { size++ }
            override fun write(b: ByteArray, off: Int, len: Int) { size += len }
        }
        val ok = DigestOutputStream(sink, md).use { body(it) }
        return if (ok) Hex.of(md.digest()) to size else null
    }
}

object Hex {
    fun of(bytes: ByteArray): String = buildString(bytes.size * 2) {
        for (b in bytes) {
            val v = b.toInt() and 0xff
            append("0123456789abcdef"[v shr 4]).append("0123456789abcdef"[v and 15])
        }
    }
}
