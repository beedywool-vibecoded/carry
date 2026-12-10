package casa.mignon.carry.core

import casa.mignon.carry.storage.StaleException
import casa.mignon.carry.storage.Storage

/** What a finished run leaves: the new base to keep on this device, and what it saw. */
data class RunResult(
    val base: Map<String, FileEntry>,
    val state: SyncState,
    /** A file was left for the next run (still being written) */
    val waiting: Boolean,
    val steps: List<Step>,
)

/**
 * One run of one sync (docs/sync.md): read state.json, plan, do the file work, write state.json
 * with rev + 1 only if nobody wrote it meanwhile (else start again, at most 3 times), new base.
 * A failure half-way throws and writes nothing to state.json: the old base stays, the next run picks up.
 */
class SyncRunner(
    private val storage: Storage,
    private val device: String,
    private val keepVersions: Int,
    private val clock: () -> Long = System::currentTimeMillis,
    /** Files done and to do, for the progress event of a big run */
    private val progress: (done: Int, total: Int) -> Unit = { _, _ -> },
) {
    /** One version folder this run filled: path → (size, why it went there). */
    private class RunVersion(val id: String) {
        val files = LinkedHashMap<String, Pair<Long, Reason>>()

        fun entry(at: Long, by: String): VersionEntry {
            val reasons = files.values.map { it.second }.toSet()
            val reason = when (reasons) {
                setOf(Reason.CONFLICT) -> Reason.CONFLICT
                setOf(Reason.REMOVED) -> Reason.REMOVED
                else -> Reason.REPLACED
            }
            return VersionEntry(id, at, by, reason, files.keys.toList(), files.values.sumOf { it.first })
        }
    }

    /**
     * What this run already did on the storage, kept across its attempts: starting again after
     * another device wrote state.json must never move or upload a file a second time. An upload or
     * move is only skipped when the storage's entry for that path is still the one it was done
     * against; the versioned files stay listed whatever the next attempt plans.
     */
    private class Memo {
        val versions = ArrayList<RunVersion>()
        /** path → (local hash uploaded, remote hash it replaced) */
        val uploads = HashMap<String, Pair<String, String?>>()
        /** path → remote hash moved away by a deleteRemote */
        val removes = HashMap<String, String>()
        /** path → local hash kept as a conflict copy */
        val kept = HashMap<String, String>()

        /** The run's version folder that doesn't hold [path] yet (a second one only if a retry needs it). */
        fun slot(path: String, now: Long, device: String, taken: Collection<String>): RunVersion =
            versions.firstOrNull { path !in it.files }
                ?: RunVersion(Ids.freshVersion(now, device, taken + versions.map { it.id })).also { versions += it }
    }

    private class Mismatch : Exception()

    fun run(id: String, folder: Folder, skip: Skip, base: Map<String, FileEntry>): RunResult {
        val memo = Memo()
        var mismatch = false
        repeat(StateStore.ATTEMPTS) {
            try {
                return attempt(id, folder, skip, base, memo)
            } catch (_: StaleException) {
                // Another device's run wrote state.json meanwhile: merge again with what it wrote
                mismatch = false
            } catch (_: Mismatch) {
                // A file changed on the storage after state.json was read: read it again
                mismatch = true
            }
        }
        if (mismatch) {
            throw CarryException(ErrorCode.IO, "A file on ${storage.kind.label} doesn't match its record. Sync again in a moment.")
        }
        throw CarryException(ErrorCode.IO, "Another device kept changing this sync. Try again.")
    }

    private fun attempt(id: String, folder: Folder, skip: Skip, base: Map<String, FileEntry>, memo: Memo): RunResult {
        val (state, token) = StateStore.readState(storage, id)
        val remote = state.files.filterKeys { SafePath.ok(it) && !skip.skips(it) }
        val local = folder.scan(base, skip)
        val now = clock()
        val steps = Merge.plan(base, local, remote, now)
        val taken = state.versions.map { it.id }

        val files = LinkedHashMap(state.files)
        val newBase = HashMap<String, FileEntry>()
        var waiting = false
        val work = steps.count { it.action != Action.ADOPT && it.action != Action.WAIT }
        var done = 0
        if (work > 0) progress(0, work)

        /** files/<path> into one of the run's versions; a file already gone is simply not versioned. */
        fun toVersion(path: String, size: Long, reason: Reason) {
            val v = memo.slot(path, now, device, taken)
            if (storage.move(Layout.file(id, path), Layout.versionFile(id, v.id, path))) v.files[path] = size to reason
        }

        fun download(path: String, entry: FileEntry) {
            try {
                folder.write(path, entry.modified, entry.hash) { out ->
                    if (!storage.download(Layout.file(id, path), out)) throw Mismatch()
                }
            } catch (_: HashMismatch) {
                throw Mismatch()
            }
            newBase[path] = entry
        }

        for (step in steps) {
            val p = step.path
            val l = local[p]
            val r = remote[p]?.takeIf { it.live }
            when (step.action) {
                Action.UPLOAD -> {
                    l!!
                    val key = l.hash to r?.hash
                    if (memo.uploads[p] != key) {
                        if (r != null) toVersion(p, r.size, Reason.REPLACED)
                        storage.upload(Layout.file(id, p), folder.source(p))
                        memo.uploads[p] = key
                    }
                    val e = l.copy(by = device, deleted = false)
                    files[p] = e
                    newBase[p] = e
                }
                Action.DELETE_REMOTE -> {
                    r!!
                    if (memo.removes[p] != r.hash) {
                        toVersion(p, r.size, Reason.REMOVED)
                        memo.removes[p] = r.hash
                    }
                    files[p] = r.copy(modified = now, by = device, deleted = true)
                }
                Action.DOWNLOAD -> download(p, r!!)
                Action.DELETE_LOCAL -> folder.delete(p)
                Action.KEEP_LOCAL -> {
                    l!!
                    if (memo.kept[p] != l.hash) {
                        val v = memo.slot(p, now, device, taken)
                        storage.upload(Layout.versionFile(id, v.id, p), folder.source(p))
                        v.files[p] = l.size to Reason.CONFLICT
                        memo.kept[p] = l.hash
                    }
                    download(p, r!!)
                }
                Action.ADOPT -> r?.let { newBase[p] = it }
                Action.WAIT -> {
                    waiting = true
                    base[p]?.let { newBase[p] = it }
                }
            }
            if (step.action != Action.ADOPT && step.action != Action.WAIT) progress(++done, work)
        }

        val added = memo.versions.filter { it.files.isNotEmpty() }.map { it.entry(now, device) }
        var versions = state.versions + added
        val dropped = if (added.isEmpty()) emptyList() else Prune.dropped(versions, keepVersions)
        versions = versions - dropped.toSet()
        val expired = Prune.expired(files, versions, now)
        expired.forEach { files.remove(it) }

        val changed = steps.any { it.action in WRITES } || added.isNotEmpty() || expired.isNotEmpty() || token == null
        var result = state
        if (changed) {
            result = state.with(rev = state.rev + 1, files = files, versions = versions)
            storage.writeText(Layout.state(id), result.text(), token)
            // Only once state.json no longer lists them: a failure here leaves unlisted folders, not
            // listed versions without files
            for (v in dropped) runCatching { storage.delete(Layout.versionDir(id, v.id)) }
        }

        // Base = the storage's state as this run left it, except what waits
        val waits = steps.filter { it.action == Action.WAIT }.mapTo(HashSet()) { it.path }
        for ((p, e) in result.files) {
            if (e.live && p !in newBase && p !in waits && SafePath.ok(p) && !skip.skips(p)) newBase[p] = e
        }
        return RunResult(newBase, result, waiting, steps)
    }

    companion object {
        private val WRITES = setOf(Action.UPLOAD, Action.DELETE_REMOTE, Action.KEEP_LOCAL)
    }
}
