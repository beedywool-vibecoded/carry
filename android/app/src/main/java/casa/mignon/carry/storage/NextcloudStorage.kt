package casa.mignon.carry.storage

import casa.mignon.carry.core.CarryException
import casa.mignon.carry.core.ErrorCode
import okhttp3.Credentials
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import org.w3c.dom.Element
import java.io.OutputStream
import java.util.Collections
import java.util.concurrent.ConcurrentHashMap
import javax.xml.parsers.DocumentBuilderFactory
import kotlin.random.Random

/**
 * Nextcloud over WebDAV: `remote.php/dav/files/<loginName>/Carry/`, the app password from Login Flow v2
 * (basic auth). Folders are made one level at a time (MKCOL can't make parents); the ones known to
 * exist are remembered so an upload costs one request.
 */
class NextcloudStorage(
    /** The server's base URL as Login Flow v2 gave it (may hold a sub-folder) */
    server: String,
    private val loginName: String,
    appPassword: String,
    client: OkHttpClient = Http.client(),
    private val sleep: (Long) -> Unit = { Thread.sleep(it) },
    private val clock: () -> Long = System::currentTimeMillis,
) : Storage {
    override val kind = StorageKind.NEXTCLOUD
    private val http = Http(client, kind, sleep)
    private val auth = Credentials.basic(loginName, appPassword)
    private val base: HttpUrl = server.toHttpUrl()
    private val root: HttpUrl = base.newBuilder()
        .addPathSegments("remote.php/dav/files").addPathSegment(loginName).addPathSegment("Carry").build()
    private val folders: MutableSet<String> = Collections.synchronizedSet(HashSet())
    /** Each conditional file's last modification time as read or written, in seconds */
    private val mtimes = ConcurrentHashMap<String, Long>()

    override fun account(): String = "$loginName@${base.host}" + if (base.port != HttpUrl.defaultPort(base.scheme)) ":${base.port}" else ""

    private fun url(path: String, folder: Boolean = false): HttpUrl {
        val b = root.newBuilder()
        if (path.isNotEmpty()) for (s in path.split('/')) b.addPathSegment(s)
        if (folder) b.addPathSegment("")
        return b.build()
    }

    private fun req(u: HttpUrl) = Request.Builder().url(u).header("Authorization", auth)

    /**
     * GETs ask for no compression: Apache's mod_deflate appends `-gzip` to the ETag of a compressed
     * answer, and that ETag would never match on the If-Match that follows.
     */
    private fun get(path: String) = req(url(path)).get().header("Accept-Encoding", "identity").build()

    override fun download(path: String, out: OutputStream): Boolean = http.call({ get(path) }) { r ->
        when {
            r.code == 404 -> false
            r.isSuccessful -> { r.body!!.byteStream().use { it.copyTo(out) }; true }
            else -> http.fail(r)
        }
    }

    override fun upload(path: String, source: Source) = put(path) { req(url(path)).put(source.body()).build() }

    override fun readBytes(path: String): Tagged? = http.call({ get(path) }) { r ->
        when {
            r.code == 404 -> null.also { mtimes.remove(path) }
            r.isSuccessful -> {
                r.headers.getDate("Last-Modified")?.let { mtimes[path] = it.time / 1000 }
                Tagged(r.body!!.bytes(), r.header("ETag") ?: r.header("OC-ETag") ?: "")
            }
            else -> http.fail(r)
        }
    }

    override fun writeBytes(path: String, bytes: ByteArray, token: String?) {
        // Nextcloud's ETag is made of the mtime in seconds, the inode and the size: two writes of the
        // same size within a second could keep it, and a stale If-Match would then go through. A
        // modification time always ahead of the last one makes every write change the ETag.
        val mtime = maxOf(clock() / 1000, (mtimes[path] ?: 0L) + 1)
        put(path, replaces = token != null) {
            val b = req(url(path)).put(bytes.toRequestBody(BINARY)).header("X-OC-MTime", mtime.toString())
            if (token == null) b.header("If-None-Match", "*") else b.header("If-Match", token)
            b.build()
        }
        mtimes[path] = mtime
    }

    /**
     * A PUT that makes the missing parent folders when the server says they're missing (409). When
     * two devices send the same file in the same instant, Nextcloud refuses one (403, or 423 with
     * file locking): that one is tried again a moment later. Not a write over a version it read
     * ([replaces]): the other device may have just changed the file, so it must be read again first.
     * The waits are random, or two devices refused together would meet again.
     */
    private fun put(path: String, replaces: Boolean = false, request: () -> Request) {
        var madeParents = false
        var refused = 0
        while (true) {
            val code = http.call(request) { r ->
                when {
                    r.isSuccessful -> 0
                    r.code == 412 -> throw StaleException()
                    (r.code == 409 || r.code == 404) && !madeParents -> r.code
                    (r.code == 403 || r.code == 423) && refused < 2 -> r.code
                    else -> http.fail(r)
                }
            }
            if (code == 0) return
            if (code == 403 || code == 423) {
                sleep(REFUSED_MS * ++refused + Random.nextLong(REFUSED_MS))
                if (replaces) throw StaleException()
                continue
            }
            remake(parentOf(path))
            madeParents = true
        }
    }

    override fun move(from: String, to: String) = transfer("MOVE", from, to)

    override fun copy(from: String, to: String) {
        if (!transfer("COPY", from, to)) throw CarryException(ErrorCode.IO, "A file is missing on Nextcloud. Sync again.")
    }

    /** False when [from] doesn't exist. */
    private fun transfer(method: String, from: String, to: String): Boolean {
        var madeParents = false
        while (true) {
            val code = http.call({
                req(url(from)).method(method, null).header("Destination", url(to).toString()).header("Overwrite", "T").build()
            }) { r ->
                when {
                    r.isSuccessful -> 0
                    r.code == 409 && !madeParents -> 409
                    r.code == 404 -> 404
                    else -> http.fail(r)
                }
            }
            if (code == 0) return true
            if (code == 404) return false
            remake(parentOf(to))
            madeParents = true
        }
    }

    override fun delete(path: String) {
        http.call({ req(url(path)).delete().build() }) { r -> if (!r.isSuccessful && r.code != 404) http.fail(r) }
        synchronized(folders) { folders.removeAll { it == path || it.startsWith("$path/") } }
    }

    override fun list(path: String): List<Item>? = propfind(path, 1)?.drop(1)

    override fun stat(path: String): Item? = propfind(path, 0)?.firstOrNull()

    override fun version(path: String): String? = stat(path)?.tag

    /** The folder (or file) itself first, then its children. */
    private fun propfind(path: String, depth: Int): List<Item>? {
        val target = url(path)
        return http.call({
            req(target).method("PROPFIND", PROPFIND.toRequestBody(XML)).header("Depth", depth.toString()).build()
        }) { r ->
            when {
                r.code == 404 -> null
                r.code == 207 -> parse(r.body!!.byteStream().use { it.readBytes() }, target)
                else -> http.fail(r)
            }
        }
    }

    private fun parse(xml: ByteArray, target: HttpUrl): List<Item> {
        val f = DocumentBuilderFactory.newInstance().apply { isNamespaceAware = true }
        val doc = f.newDocumentBuilder().parse(xml.inputStream())
        val self = target.pathSegments.filter { it.isNotEmpty() }
        val responses = doc.getElementsByTagNameNS(DAV, "response")
        var first: Item? = null
        val rest = ArrayList<Item>()
        for (i in 0 until responses.length) {
            val e = responses.item(i) as Element
            val href = e.getElementsByTagNameNS(DAV, "href").item(0)?.textContent ?: continue
            val segs = base.resolve(href)?.pathSegments?.filter { it.isNotEmpty() } ?: continue
            val folder = e.getElementsByTagNameNS(DAV, "collection").length > 0
            val size = e.getElementsByTagNameNS(DAV, "getcontentlength").item(0)?.textContent?.trim()?.toLongOrNull() ?: 0L
            val tag = e.getElementsByTagNameNS(DAV, "getetag").item(0)?.textContent?.trim().orEmpty()
            val item = Item(segs.lastOrNull() ?: "", folder, size, tag)
            if (segs == self) first = item else rest += item
        }
        return listOfNotNull(first) + rest
    }

    /** Makes [dir] and its missing parents, `Carry` included. [fresh]: don't trust what's remembered. */
    fun mkdirs(dir: String, fresh: Boolean = false) {
        if (fresh) folders.clear()
        val parts = if (dir.isEmpty()) emptyList() else dir.split('/')
        for (i in 0..parts.size) {
            val p = parts.take(i).joinToString("/")
            if (p in folders) continue
            http.call({ req(url(p, folder = true)).method("MKCOL", null).build() }) { r ->
                // 405: it exists already
                if (!r.isSuccessful && r.code != 405) http.fail(r)
            }
            folders += p
        }
    }

    /**
     * The server said [dir] is missing (another device may have removed it, or it's new): only the
     * missing levels are made, from the deepest up, not the whole path from the top again.
     */
    private fun remake(dir: String) {
        synchronized(folders) { folders.removeAll { it == dir || it.startsWith("$dir/") } }
        val mkcol = { http.call({ req(url(dir, folder = true)).method("MKCOL", null).build() }) { r -> r.code } }
        var code = mkcol()
        if (code == 409 && dir.isNotEmpty()) {
            remake(parentOf(dir))
            code = mkcol()
        }
        // 405: it exists already
        if (code !in 200..299 && code != 405) {
            throw CarryException(ErrorCode.IO, Messages.io(kind), java.io.IOException("HTTP $code MKCOL $dir"))
        }
        folders += dir
    }

    private fun parentOf(path: String) = path.substringBeforeLast('/', "")

    companion object {
        private const val DAV = "DAV:"
        private const val REFUSED_MS = 400L
        private val BINARY = "application/octet-stream".toMediaType()
        private val XML = "application/xml; charset=utf-8".toMediaType()
        private const val PROPFIND = """<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:getcontentlength/><d:getetag/></d:prop></d:propfind>"""
    }
}
