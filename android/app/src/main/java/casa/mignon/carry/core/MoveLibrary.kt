package casa.mignon.carry.core

import casa.mignon.carry.storage.Source
import casa.mignon.carry.storage.Storage
import casa.mignon.carry.storage.walk
import java.io.File

/**
 * Moving the library to another storage (docs/sync.md, "Moving to another storage"): every file of
 * `Carry/` copied as it is, each size checked, carry.json last (so a half-done move leaves no
 * library there and can simply start again), then `moved` set in the old carry.json. The old files
 * stay.
 */
class MoveLibrary(
    private val from: Storage,
    private val to: Storage,
    private val device: String,
    /** Where each file waits between the download and the upload */
    private val scratch: File,
    private val clock: () -> Long = System::currentTimeMillis,
    private val progress: (done: Int, total: Int) -> Unit = { _, _ -> },
) {
    fun move(): Library {
        val (library, _) = StateStore.readLibrary(from)
            ?: throw CarryException(ErrorCode.IO, "There is no library on ${from.kind.label} to move.")
        if (to.readText(Layout.LIBRARY) != null) {
            throw CarryException(ErrorCode.IO, "${to.kind.label} already has a Carry library.")
        }
        val all = from.walk("").filter { it.first != Layout.LIBRARY }
        progress(0, all.size + 1)
        scratch.parentFile?.mkdirs()
        try {
            for ((i, entry) in all.withIndex()) {
                val (path, item) = entry
                scratch.outputStream().use { out ->
                    if (!from.download(path, out)) throw CarryException(ErrorCode.IO, "A file vanished during the move. Try again.")
                }
                to.upload(path, Source(scratch.length()) { scratch.inputStream() })
                val copied = to.stat(path)
                if (copied == null || copied.size != item.size) {
                    throw CarryException(ErrorCode.IO, "A file didn't copy to ${to.kind.label} whole. Try again.")
                }
                progress(i + 1, all.size + 1)
            }
        } finally {
            scratch.delete()
        }
        val moved = library.withMoved(null)
        to.writeText(Layout.LIBRARY, moved.text(), null)
        StateStore.updateLibrary(from) { it.withMoved(Moved(to.kind.id, clock(), device)) }
        progress(all.size + 1, all.size + 1)
        return moved
    }
}
