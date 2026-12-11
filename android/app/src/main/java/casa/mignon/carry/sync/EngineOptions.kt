package casa.mignon.carry.sync

import android.os.Environment
import casa.mignon.carry.core.ActivityEntry
import casa.mignon.carry.core.Browse
import casa.mignon.carry.core.CarryException
import casa.mignon.carry.core.Crypto
import casa.mignon.carry.core.ErrorCode
import casa.mignon.carry.core.Ids
import casa.mignon.carry.core.Layout
import casa.mignon.carry.core.LibSync
import casa.mignon.carry.core.Mode
import casa.mignon.carry.core.SafePath
import casa.mignon.carry.core.StateStore
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

// The 0.2 options of docs/options.md that act on one sync: send only, skip patterns, encryption,
// activity and browsing. Same engine, same lock: kept apart only to keep Engine.kt readable.

private fun wrongPassphrase() = CarryException(ErrorCode.LOCKED, "Wrong passphrase.")

/** mode and keepDeleted are this device's; skip is shared (a conditional carry.json write). */
fun Engine.setSyncOptions(id: String, o: JSONObject): JSONObject {
    syncOf(id)
    if (o.has("mode") || o.has("keepDeleted")) {
        local.updateSync(id) { l ->
            l.copy(
                mode = if (o.has("mode")) Mode.of(o.optString("mode")) else l.mode,
                keepDeleted = if (o.has("keepDeleted")) o.optBoolean("keepDeleted") else l.keepDeleted,
            )
        }
    }
    val skip = o.optJSONArray("skip")
    if (skip != null) {
        val clean = (0 until skip.length()).map { skip.optString(it).trim() }.filter { it.isNotEmpty() }.distinct()
        locked {
            local.library = StateStore.updateLibrary(requireStorage()) { l ->
                l.withSyncs(l.syncs.map { if (it.id == id) it.with(skip = clean) else it })
            }
        }
    }
    emitStatus()
    kick(id)
    return status()
}

/** Opens an encrypted sync on this device: its folder key is kept (Keystore-wrapped) until it's removed. */
fun Engine.unlock(id: String, passphrase: String): JSONObject {
    val c = syncOf(id).crypto ?: return status()
    if (c.v != 1) throw CarryException(ErrorCode.IO, "Update Carry to sync this folder.")
    val k = Crypto.unwrapKey(c.key, Crypto.kek(passphrase, c.salt, c.iter)) ?: throw wrongPassphrase()
    local.setKey(id, k)
    emitStatus()
    kick(id)
    return status()
}

/** Re-wraps the folder key with a new passphrase: nothing else on the storage changes. */
fun Engine.changePassphrase(id: String, old: String, passphrase: String): JSONObject {
    val c = syncOf(id).crypto ?: throw CarryException(ErrorCode.IO, "This folder isn't encrypted.")
    checkPassphrase(passphrase)
    val k = Crypto.unwrapKey(c.key, Crypto.kek(old, c.salt, c.iter)) ?: throw wrongPassphrase()
    val next = Crypto.wrap(k, passphrase)
    locked {
        local.library = StateStore.updateLibrary(requireStorage()) { l ->
            if (l.sync(id)?.crypto != c) throw CarryException(ErrorCode.IO, "The passphrase was just changed on another device. Try again.")
            l.withSyncs(l.syncs.map { if (it.id == id) it.with(crypto = next) else it })
        }
    }
    local.setKey(id, k)
    return status().also { emitStatus() }
}

/**
 * Encryption on ([passphrase]) or off (null): a new sync from this device's folder, `replaces` the
 * old one, then the old one goes everywhere, versions included (docs/options.md §7). The old sync
 * runs first, so what other devices sent is in the folder before it is copied.
 */
fun Engine.setEncryption(id: String, passphrase: String?): JSONObject {
    val old = syncOf(id)
    if ((passphrase != null) == old.encrypted) return status()
    val l = local.syncs()[id]
    if (l?.folder == null) throw CarryException(ErrorCode.IO, "Choose this folder's place on this phone first.")
    // A send-only folder lacks what the others sent: the new sync would lose it
    if (l.mode != Mode.BOTH) throw CarryException(ErrorCode.IO, "Sync both ways on this phone first.")
    if (old.encrypted && local.key(id) == null) throw CarryException(ErrorCode.LOCKED, "Enter the passphrase to open this folder.")
    passphrase?.let { checkPassphrase(it) }
    val crypto = passphrase?.let { Crypto.create(it) }
    val newId = Ids.random(8)
    locked {
        val s = requireStorage()
        val lib = refreshLibrary(s)
        runOne(old, l, lib.keepVersions, null)
        val next = LibSync(newId, old.name, old.preset, now(), old.skip, crypto?.second, replaces = id)
        crypto?.let { local.setKey(newId, it.first) }
        local.updateSync(newId) { LocalSync(l.folder, mode = l.mode, keepDeleted = l.keepDeleted) }
        local.setBase(newId, null)
        try {
            // Listed before its files are up: other devices see it, but only follow once the old one goes
            local.library = StateStore.updateLibrary(s) { lb -> lb.withSyncs(lb.syncs + next).let { it.withDevice(me(it, extra = setOf(newId))) } }
            runOne(next, local.syncs()[newId]!!, lib.keepVersions, if (passphrase != null) "Encrypting" else "Decrypting")
        } catch (e: Exception) {
            // Half done: the old sync stays as it was, the new one goes
            runCatching {
                local.library = StateStore.updateLibrary(s) { lb -> lb.withSyncs(lb.syncs.filter { it.id != newId }) }
                s.delete(Layout.sync(newId))
            }
            forget(newId)
            throw e
        }
        local.library = StateStore.updateLibrary(s) { lb ->
            val kept = lb.withSyncs(lb.syncs.filter { it.id != id })
            kept.withDevice(me(kept, drop = setOf(id)))
        }
        forget(id)
        runCatching { s.delete(Layout.sync(id)) }
    }
    Triggers.apply(app)
    return status().also { emitStatus() }
}

/** bridge.ts `ActivityItem[]`, newest first. */
fun Engine.activity(id: String): JSONArray {
    val st = storageFor(syncOf(id))
    val lib = local.library
    val out = JSONArray()
    for (a: ActivityEntry in StateStore.readState(st, id).first.activity) {
        val name = lib?.device(a.device)?.name ?: if (a.device == local.deviceId) local.deviceName else "Another device"
        out.put(a.toJson().put("device", name))
    }
    return out
}

fun Engine.listFiles(id: String, version: String?): JSONArray =
    JSONArray(Browse.list(storageFor(syncOf(id)), id, version).map { it.toJson() })

/** One file to Download/Carry/<sync name>/<path>, decrypted on the way; its full path. */
fun Engine.saveFile(id: String, path: String, version: String?): String {
    val sync = syncOf(id)
    if (!SafePath.ok(path)) throw CarryException(ErrorCode.IO, "This file can't be saved.")
    if (!filesAccess()) throw CarryException(ErrorCode.ACCESS, "Can't save files. Allow file access in Settings.")
    val st = storageFor(sync)
    val name = sync.name.replace('/', ' ').trim().ifEmpty { "Folder" }
    @Suppress("DEPRECATION")
    val dl = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS)
    val target = File(File(File(dl, "Carry"), name), path)
    target.parentFile?.mkdirs()
    val tmp = File(target.parentFile, ".carry-" + Ids.random(6) + ".tmp")
    try {
        val found = tmp.outputStream().use { out ->
            st.download(if (version == null) Layout.file(id, path) else Layout.versionFile(id, version, path), out)
        }
        if (!found) throw CarryException(ErrorCode.IO, "This file is no longer on ${st.kind.label}.")
        // A file saved before is replaced: it is a copy, the storage keeps the original
        if (!tmp.renameTo(target)) {
            target.delete()
            if (!tmp.renameTo(target)) throw CarryException(ErrorCode.IO, "Can't save this file in Downloads.")
        }
    } finally {
        tmp.delete()
    }
    return target.absolutePath
}
