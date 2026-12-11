package casa.mignon.carry.storage

import casa.mignon.carry.core.CarryException
import casa.mignon.carry.core.ErrorCode
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.MultipartBody
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import org.json.JSONArray
import org.json.JSONObject
import java.io.OutputStream
import java.util.concurrent.ConcurrentHashMap

/** An access token for Drive; [fresh] asks for a new one after Drive refused the last. */
fun interface TokenSource {
    fun token(fresh: Boolean): String
}

/**
 * Google Drive REST v3 with the `drive.file` scope: Carry only sees the `Carry` folder it made and
 * what is inside. Drive has ids, not paths: a path is resolved one name at a time from that folder.
 * Folder ids are remembered (they rarely change); file ids never are, because another device's run
 * moves `files/<path>` into `versions/` and uploads a new file with a new id.
 */
class DriveStorage(
    private val tokens: TokenSource,
    client: OkHttpClient = Http.client(),
    private val api: HttpUrl = "https://www.googleapis.com/".toHttpUrl(),
    sleep: (Long) -> Unit = { Thread.sleep(it) },
    private var email: String = "",
) : Storage {
    override val kind = StorageKind.DRIVE
    private val http = Http(client, kind, sleep)
    private val folderIds = ConcurrentHashMap<String, String>()

    private data class DFile(val id: String, val name: String, val folder: Boolean, val size: Long, val version: String)

    override fun account(): String {
        if (email.isEmpty()) {
            val o = json(get(api("drive/v3/about").addQueryParameter("fields", "user(emailAddress)").build()))
            email = o.optJSONObject("user")?.optString("emailAddress").orEmpty()
        }
        return email
    }

    // ---- Requests ----

    private fun api(path: String): HttpUrl.Builder = api.newBuilder().addPathSegments(path)

    /** Every request carries a token; a 401 gets one fresh token and one more try. */
    private fun <T> send(build: (Request.Builder) -> Request.Builder, handle: (Response) -> T): T {
        var fresh = false
        while (true) {
            val token = tokens.token(fresh)
            val retry = http.call({ build(Request.Builder()).header("Authorization", "Bearer $token").build() }) { r ->
                if (r.code == 401 && !fresh) null else Holder(handle(r))
            }
            if (retry != null) return retry.value
            fresh = true
        }
    }

    private class Holder<T>(val value: T)

    private fun get(url: HttpUrl): String = send({ it.url(url).get() }) { r -> if (r.isSuccessful) r.body!!.string() else fail(r) }

    private fun json(text: String) = JSONObject(text)

    /** Drive's error body says why a 403 happened: full, or too many requests. */
    private fun fail(r: Response): Nothing {
        val body = runCatching { r.peekBody(16_384).string() }.getOrDefault("")
        if (r.code == 403 && (body.contains("rateLimitExceeded") || body.contains("userRateLimitExceeded"))) {
            throw CarryException(ErrorCode.OFFLINE, "Google Drive is busy. Try again in a few minutes.")
        }
        http.fail(r, quota = body.contains("storageQuotaExceeded") || body.contains("quotaExceeded"))
    }

    // ---- Names to ids ----

    private fun query(q: String): List<DFile> {
        val out = ArrayList<DFile>()
        var page: String? = null
        do {
            val u = api("drive/v3/files")
                .addQueryParameter("q", q)
                .addQueryParameter("spaces", "drive")
                .addQueryParameter("pageSize", "1000")
                .addQueryParameter("fields", "nextPageToken,files(id,name,mimeType,size,version)")
            page?.let { u.addQueryParameter("pageToken", it) }
            val o = json(get(u.build()))
            val files = o.optJSONArray("files") ?: JSONArray()
            for (i in 0 until files.length()) out += parseFile(files.getJSONObject(i))
            page = o.optString("nextPageToken").ifEmpty { null }
        } while (page != null)
        return out
    }

    private fun parseFile(o: JSONObject) = DFile(
        o.getString("id"), o.optString("name"), o.optString("mimeType") == FOLDER,
        o.optString("size").toLongOrNull() ?: 0L, o.optString("version"),
    )

    private fun child(parent: String, name: String): DFile? =
        query("'${esc(parent)}' in parents and name = '${esc(name)}' and trashed = false").firstOrNull()

    private fun rootId(create: Boolean): String? {
        folderIds[""]?.let { return it }
        val found = query("name = 'Carry' and 'root' in parents and mimeType = '$FOLDER' and trashed = false").firstOrNull()
        val id = found?.id ?: if (create) makeFolder("root", "Carry") else return null
        folderIds[""] = id
        return id
    }

    private fun makeFolder(parent: String, name: String): String {
        val meta = JSONObject().put("name", name).put("mimeType", FOLDER).put("parents", JSONArray().put(parent))
        val u = api("drive/v3/files").addQueryParameter("fields", "id").build()
        return send({ it.url(u).post(meta.toString().toRequestBody(JSON)) }) { r ->
            if (r.isSuccessful) json(r.body!!.string()).getString("id") else fail(r)
        }
    }

    /** The id of folder [dir] (made when [create]), or null when it doesn't exist. */
    private fun folderId(dir: String, create: Boolean): String? {
        if (dir.isEmpty()) return rootId(create)
        folderIds[dir]?.let { return it }
        val parent = folderId(dir.substringBeforeLast('/', ""), create) ?: return null
        val name = dir.substringAfterLast('/')
        val found = child(parent, name)
        val id = when {
            found != null && found.folder -> found.id
            create -> makeFolder(parent, name)
            else -> return null
        }
        folderIds[dir] = id
        return id
    }

    /** A file or folder by path, read fresh from Drive. */
    private fun find(path: String): DFile? {
        val parent = folderId(path.substringBeforeLast('/', ""), false) ?: return null
        return child(parent, path.substringAfterLast('/'))
    }

    /** Folder ids may be stale after another device removed a sync: forget them under [path]. */
    private fun forget(path: String) {
        folderIds.keys.removeIf { it == path || it.startsWith("$path/") }
    }

    /** Runs [op]; a 404 (a remembered folder gone) clears the folder cache and tries once more. */
    private fun <T> withFreshIds(op: () -> T): T = try {
        op()
    } catch (e: NotFound) {
        folderIds.clear()
        op()
    }

    private class NotFound : Exception()

    // ---- Storage ----

    override fun download(path: String, out: OutputStream): Boolean {
        val f = find(path)?.takeIf { !it.folder } ?: return false
        val u = api("drive/v3/files/${f.id}").addQueryParameter("alt", "media").build()
        return send({ it.url(u).get() }) { r ->
            when {
                r.code == 404 -> false
                r.isSuccessful -> { r.body!!.byteStream().use { s -> s.copyTo(out) }; true }
                else -> fail(r)
            }
        }
    }

    override fun upload(path: String, source: Source) = withFreshIds {
        val parent = folderId(path.substringBeforeLast('/', ""), true)!!
        val existing = child(parent, path.substringAfterLast('/'))
        resumable(existing?.id, parent, path.substringAfterLast('/'), source)
    }

    /** A resumable upload in one go: a session first, then the bytes, streamed. */
    private fun resumable(id: String?, parent: String, name: String, source: Source) {
        val u = (if (id == null) api("upload/drive/v3/files") else api("upload/drive/v3/files/$id"))
            .addQueryParameter("uploadType", "resumable").addQueryParameter("fields", "id").build()
        val meta = JSONObject().put("name", name)
        if (id == null) meta.put("parents", JSONArray().put(parent))
        val session = send({
            val body = meta.toString().toRequestBody(JSON)
            (if (id == null) it.url(u).post(body) else it.url(u).patch(body))
                .header("X-Upload-Content-Type", "application/octet-stream")
                .header("X-Upload-Content-Length", source.size.toString())
        }) { r ->
            when {
                r.code == 404 -> throw NotFound()
                r.isSuccessful -> r.header("Location") ?: throw CarryException(ErrorCode.IO, Messages.io(kind))
                else -> fail(r)
            }
        }
        val target = session.toHttpUrl()
        send({ it.url(target).put(source.body()) }) { r -> if (!r.isSuccessful) fail(r) }
    }

    override fun readBytes(path: String): Tagged? {
        val f = find(path)?.takeIf { !it.folder } ?: return null
        // The version is read before the content: if the file changes in between, the write that
        // follows presents an older version and is refused, never the reverse
        val u = api("drive/v3/files/${f.id}").addQueryParameter("alt", "media").build()
        val bytes = send({ it.url(u).get() }) { r ->
            when {
                r.code == 404 -> null
                r.isSuccessful -> r.body!!.bytes()
                else -> fail(r)
            }
        } ?: return null
        return Tagged(bytes, f.version)
    }

    override fun writeBytes(path: String, bytes: ByteArray, token: String?) = withFreshIds {
        val parent = folderId(path.substringBeforeLast('/', ""), true)!!
        val name = path.substringAfterLast('/')
        val current = child(parent, name)
        // Drive has no If-Match: the version is read again right before the write (docs/sync.md)
        if (token == null && current != null) throw StaleException()
        if (token != null && (current == null || current.version != token)) throw StaleException()
        if (current == null) {
            val meta = JSONObject().put("name", name).put("parents", JSONArray().put(parent))
            val body = MultipartBody.Builder().setType(RELATED)
                .addPart(meta.toString().toRequestBody(JSON))
                .addPart(bytes.toRequestBody(BINARY))
                .build()
            val u = api("upload/drive/v3/files").addQueryParameter("uploadType", "multipart").addQueryParameter("fields", "id").build()
            send({ it.url(u).post(body) }) { r -> if (r.code == 404) throw NotFound() else if (!r.isSuccessful) fail(r) }
        } else {
            val u = api("upload/drive/v3/files/${current.id}").addQueryParameter("uploadType", "media").addQueryParameter("fields", "id").build()
            send({ it.url(u).patch(bytes.toRequestBody(BINARY)) }) { r -> if (!r.isSuccessful) fail(r) }
        }
    }

    override fun move(from: String, to: String): Boolean = withFreshIds {
        val f = find(from) ?: return@withFreshIds false
        val oldParent = folderId(from.substringBeforeLast('/', ""), false)!!
        val newParent = folderId(to.substringBeforeLast('/', ""), true)!!
        // Drive allows two files with one name: the one in the way goes first
        child(newParent, to.substringAfterLast('/'))?.let { if (it.id != f.id) deleteId(it.id) }
        val u = api("drive/v3/files/${f.id}")
            .addQueryParameter("addParents", newParent).addQueryParameter("removeParents", oldParent)
            .addQueryParameter("fields", "id").build()
        val meta = JSONObject().put("name", to.substringAfterLast('/'))
        send({ it.url(u).patch(meta.toString().toRequestBody(JSON)) }) { r ->
            if (r.code == 404) throw NotFound() else if (!r.isSuccessful) fail(r)
        }
        if (f.folder) forget(from)
        true
    }

    override fun copy(from: String, to: String) = withFreshIds {
        val f = find(from)?.takeIf { !it.folder } ?: throw CarryException(ErrorCode.IO, "A file is missing on Google Drive. Sync again.")
        val newParent = folderId(to.substringBeforeLast('/', ""), true)!!
        child(newParent, to.substringAfterLast('/'))?.let { deleteId(it.id) }
        val u = api("drive/v3/files/${f.id}/copy").addQueryParameter("fields", "id").build()
        val meta = JSONObject().put("name", to.substringAfterLast('/')).put("parents", JSONArray().put(newParent))
        send({ it.url(u).post(meta.toString().toRequestBody(JSON)) }) { r ->
            if (r.code == 404) throw NotFound() else if (!r.isSuccessful) fail(r)
        }
    }

    override fun delete(path: String) {
        val f = (if (path.isEmpty()) rootId(false)?.let { DFile(it, "Carry", true, 0, "") } else find(path)) ?: return
        deleteId(f.id)
        forget(path)
    }

    private fun deleteId(id: String) {
        val u = api("drive/v3/files/$id").build()
        send({ it.url(u).delete() }) { r -> if (!r.isSuccessful && r.code != 404) fail(r) }
    }

    override fun list(path: String): List<Item>? {
        val id = folderId(path, false) ?: return null
        return query("'${esc(id)}' in parents and trashed = false").map { Item(it.name, it.folder, it.size) }
    }

    override fun stat(path: String): Item? {
        if (path.isEmpty()) return rootId(false)?.let { Item("Carry", true, 0) }
        return find(path)?.let { Item(it.name, it.folder, it.size, it.version) }
    }

    override fun version(path: String): String? = find(path)?.takeIf { !it.folder }?.version

    companion object {
        const val FOLDER = "application/vnd.google-apps.folder"
        private val JSON = "application/json; charset=utf-8".toMediaType()
        private val RELATED = "multipart/related".toMediaType()
        private val BINARY = "application/octet-stream".toMediaType()

        /** Drive's query strings quote names with ' and escape \ and ' */
        fun esc(s: String) = s.replace("\\", "\\\\").replace("'", "\\'")
    }
}
