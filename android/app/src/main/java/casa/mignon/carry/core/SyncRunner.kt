package casa.mignon.carry.core

import casa.mignon.carry.storage.StaleException
import casa.mignon.carry.storage.Storage
import org.json.JSONObject
import java.io.OutputStream
import java.security.DigestOutputStream
import java.security.MessageDigest

/** What a finished run leaves: the new base to keep on this device, and what it saw and did. */
data class RunResult(
    val base: Map<String, FileEntry>,
    val state: SyncState,
    /** A file was left for the next run (still being written) */
    val waiting: Boolean,
    /** The steps the run carried out (after send-only dropped some), adopt and wait included */
    val steps: List<Step>,
)

/** This device's part of a sync (docs/options.md §2): never shared. */
data class SyncOptions(val mode: Mode = Mode.BOTH, val keepDeleted: Boolean = true)

/**
 * One run of one sync (docs/sync.md): read state.json, plan, do the file work, write state.json
 * with rev + 1 only if nobody wrote it meanwhile (else start again, at most 3 times), new base.
 * A failure half-way throws and writes nothing to state.json: the old base stays, the next run picks up
 * (with [journal], without doing again what was done).
 */
class SyncRunner(
    private val storage: Storage,
    private val device: String,
    private val keepVersions: Int,
    private val clock: () -> Long = System::currentTimeMillis,
    /** Files done and to do, for the progress event of a big run */
    private val progress: (done: Int, total: Int) -> Unit = { _, _ -> },
    /** Right before each file this run downloads: how many it already did, and has in all */
    private val downloading: (done: Int, total: Int) -> Unit = { _, _ -> },
    private val options: SyncOptions = SyncOptions(),
    private val journal: Journal = MemoryJournal(),
    /** Checked before each file: true stops the run there (CANCELLED); the journal keeps what it did */
    private val stopped: () -> Boolean = { false },
) {
    /** One version folder this run filled: path → (size, why it went there). */
    private class RunVersion(val id: String) {
        val files = LinkedHashMap<String, Pair<Long, Reason>>()

        fun entry(at: Long, by: String): VersionEntry {
            val reason = when (files.values.map { it.second }.toSet()) {
                setOf(Reason.CONFLICT) -> Reason.CONFLICT
                setOf(Reason.REMOVED) -> Reason.REMOVED
                else -> Reason.REPLACED
            }
            return VersionEntry(id, at, by, reason, files.keys.toList(), files.values.sumOf { it.first })
        }
    }

    /**
     * What this run already did on the storage, kept across its attempts (and, through the journal,
     * across a cut run and the next): an upload or move is only skipped when the storage's entry for
     * that path is still the one it was done against; versioned files stay listed whatever the next
     * attempt plans.
     */
    private inner class Memo {
        val versions = ArrayList<RunVersion>()
        /** path → (local hash uploaded, remote hash it replaced) */
        val uploads = HashMap<String, Pair<String, String?>>()
        /** path → remote hash moved away by a deleteRemote */
        val removes = HashMap<String, String>()
        /** path → local hash kept as a conflict copy */
        val kept = HashMap<String, String>()

        /** The run's version folder that doesn't hold [path] yet (a second one only if a retry needs it). */
        fun slot(path: String, now: Long, taken: Collection<String>): RunVersion =
            versions.firstOrNull { path !in it.files }
                ?: RunVersion(Ids.freshVersion(now, device, taken + versions.map { it.id })).also { versions += it }

        fun versioned(v: RunVersion, path: String, size: Long, reason: Reason) {
            v.files[path] = size to reason
            journal.append(JSONObject().put("op", "version").put("v", v.id).put("path", path).put("size", size).put("reason", reason.id))
        }

        fun uploaded(path: String, local: String, remote: String?) {
            uploads[path] = local to remote
            journal.append(JSONObject().put("op", "upload").put("path", path).put("local", local).put("remote", remote ?: JSONObject.NULL))
        }

        fun removed(path: String, remote: String) {
            removes[path] = remote
            journal.append(JSONObject().put("op", "remove").put("path", path).put("remote", remote))
        }

        fun keptLocal(path: String, local: String) {
            kept[path] = local
            journal.append(JSONObject().put("op", "keep").put("path", path).put("local", local))
        }

        /** [path] left [v] again (see [settle]): as if this run had never touched it. */
        fun forget(v: RunVersion, path: String) {
            v.files.remove(path)
            uploads.remove(path)
            removes.remove(path)
            journal.append(JSONObject().put("op", "back").put("v", v.id).put("path", path))
        }

        /** What a cut run noted, read back. */
        fun load() {
            for (o in journal.lines()) {
                val path = o.optString("path")
                when (o.optString("op")) {
                    "version" -> {
                        val id = o.optString("v")
                        val v = versions.firstOrNull { it.id == id } ?: RunVersion(id).also { versions += it }
                        v.files[path] = o.optLong("size") to Reason.of(o.optString("reason"))
                    }
                    "upload" -> uploads[path] = o.optString("local") to (if (o.isNull("remote")) null else o.optString("remote"))
                    "remove" -> removes[path] = o.optString("remote")
                    "keep" -> kept[path] = o.optString("local")
                    "back" -> {
                        versions.firstOrNull { it.id == o.optString("v") }?.files?.remove(path)
                        uploads.remove(path)
                        removes.remove(path)
                    }
                }
            }
        }
    }

    private class Mismatch : Exception()

    fun run(id: String, folder: Folder, skip: Skip, base: Map<String, FileEntry>): RunResult {
        val memo = Memo()
        memo.load()
        var mismatch = false
        repeat(StateStore.ATTEMPTS) {
            try {
                return attempt(id, folder, skip, base, memo).also { journal.clear() }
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

    private fun hash(path: String): String? {
        val sha = MessageDigest.getInstance("SHA-256")
        val found = storage.download(path, DigestOutputStream(Nowhere, sha))
        return if (found) sha.digest().joinToString("") { "%02x".format(it) } else null
    }

    /**
     * Another device finished its run in the middle of this one's file work, on the same path: the
     * file this run moved into its version may be that device's new one, not the one state.json
     * described then. It goes back to files/ (over this device's copy, still in the folder), and
     * the merge starts from a storage that matches state.json again.
     */
    private fun settle(id: String, state: SyncState, memo: Memo) {
        for (p in memo.uploads.keys + memo.removes.keys) {
            val before = memo.uploads[p]?.second ?: memo.removes[p] ?: continue
            val r = state.files[p]?.takeIf { it.live } ?: continue
            if (r.hash == before) continue
            val v = memo.versions.firstOrNull { v -> v.files[p]?.let { it.second != Reason.CONFLICT } == true } ?: continue
            if (state.versions.any { it.id == v.id }) continue
            val kept = Layout.versionFile(id, v.id, p)
            val keptHash = hash(kept)
            if (hash(Layout.file(id, p)) == r.hash) {
                // Already the other device's file: only a version that is gone or the same is dropped
                if (keptHash != null && keptHash != r.hash) continue
                storage.delete(kept)
                memo.forget(v, p)
            } else if (keptHash == r.hash && storage.move(kept, Layout.file(id, p))) {
                memo.forget(v, p)
            }
        }
    }

    private fun attempt(id: String, folder: Folder, skip: Skip, base: Map<String, FileEntry>, memo: Memo): RunResult {
        val (state, token) = StateStore.readState(storage, id)
        settle(id, state, memo)
        val remote = state.files.filterKeys { SafePath.ok(it) && !skip.skips(it) }
        val local = folder.scan(base, skip)
        val now = clock()
        val planned = Merge.plan(base, local, remote, now)
        val steps = Merge.direct(planned, options.mode, options.keepDeleted)
        // Paths whose action send-only dropped, or that wait: their base stays as it was
        val held = planned.map { it.path }.toSet() - steps.filter { it.action != Action.WAIT }.map { it.path }.toSet()
        val taken = state.versions.map { it.id }

        val files = LinkedHashMap(state.files)
        val newBase = HashMap<String, FileEntry>()
        var waiting = false
        val work = steps.count { it.action !in QUIET }
        var done = 0
        if (work > 0) progress(0, work)

        /** files/<path> into one of the run's versions; a file already gone is simply not versioned. */
        fun toVersion(path: String, size: Long, reason: Reason) {
            val v = memo.slot(path, now, taken)
            if (storage.move(Layout.file(id, path), Layout.versionFile(id, v.id, path))) memo.versioned(v, path, size, reason)
        }

        val downloads = steps.count { it.action == Action.DOWNLOAD || it.action == Action.KEEP_LOCAL }
        var downloaded = 0

        fun download(path: String, entry: FileEntry) {
            downloading(downloaded++, downloads)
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
            if (step.action !in QUIET && stopped()) throw CarryException(ErrorCode.CANCELLED, "Paused.")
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
                        memo.uploaded(p, l.hash, r?.hash)
                    }
                    val e = l.copy(by = device, deleted = false)
                    files[p] = e
                    newBase[p] = e
                }
                Action.DELETE_REMOTE -> {
                    r!!
                    if (memo.removes[p] != r.hash) {
                        toVersion(p, r.size, Reason.REMOVED)
                        memo.removed(p, r.hash)
                    }
                    files[p] = r.copy(modified = now, by = device, deleted = true)
                }
                Action.DOWNLOAD -> download(p, r!!)
                Action.DELETE_LOCAL -> folder.delete(p)
                Action.KEEP_LOCAL -> {
                    l!!
                    if (memo.kept[p] != l.hash) {
                        val v = memo.slot(p, now, taken)
                        storage.upload(Layout.versionFile(id, v.id, p), folder.source(p))
                        memo.versioned(v, p, l.size, Reason.CONFLICT)
                        memo.keptLocal(p, l.hash)
                    }
                    download(p, r!!)
                }
                Action.ADOPT -> r?.let { newBase[p] = it }
                Action.WAIT -> waiting = true
            }
            if (step.action !in QUIET) progress(++done, work)
        }
        for (p in held) base[p]?.let { newBase[p] = it }

        // A version a cut run made and that state.json already lists (written, then cut before the
        // journal was cleared) isn't added twice
        val added = memo.versions.filter { it.files.isNotEmpty() && it.id !in taken }.map { it.entry(now, device) }
        var versions = state.versions + added
        val dropped = if (added.isEmpty()) emptyList() else Prune.dropped(versions, keepVersions)
        versions = versions - dropped.toSet()
        val expired = Prune.expired(files, versions, now)
        expired.forEach { files.remove(it) }

        val did = steps.filter { it.action !in QUIET }
        var activity = state.activity
        if (did.isNotEmpty()) {
            val n = { a: Action -> did.count { it.action == a } }
            activity = (
                listOf(
                    ActivityEntry(
                        now, device,
                        up = n(Action.UPLOAD),
                        down = n(Action.DOWNLOAD) + n(Action.KEEP_LOCAL),
                        removed = n(Action.DELETE_REMOTE) + n(Action.DELETE_LOCAL),
                        conflicts = n(Action.KEEP_LOCAL),
                        paths = did.map { it.path }.sortedWith(ByteOrder).take(ActivityEntry.PATHS),
                    ),
                ) + state.activity
                ).take(ActivityEntry.KEEP)
        }

        val changed = did.isNotEmpty() || added.isNotEmpty() || expired.isNotEmpty() || token == null
        var result = state
        if (changed) {
            result = state.with(rev = state.rev + 1, files = files, versions = versions, activity = activity)
            storage.writeText(Layout.state(id), result.text(), token)
            // Only once state.json no longer lists them: a failure here leaves unlisted folders, not
            // listed versions without files
            for (v in dropped) runCatching { storage.delete(Layout.versionDir(id, v.id)) }
        }

        // Base = the storage's state as this run left it, except what waits or was dropped
        for ((p, e) in result.files) {
            if (e.live && p !in newBase && p !in held && SafePath.ok(p) && !skip.skips(p)) newBase[p] = e
        }
        return RunResult(newBase, result, waiting, steps)
    }

    /** OutputStream.nullOutputStream() needs Android 13. */
    private object Nowhere : OutputStream() {
        override fun write(b: Int) = Unit
        override fun write(b: ByteArray, off: Int, len: Int) = Unit
    }

    companion object {
        private val QUIET = setOf(Action.ADOPT, Action.WAIT)
    }
}
