package casa.mignon.carry

import casa.mignon.carry.core.CarryException
import casa.mignon.carry.core.ErrorCode
import casa.mignon.carry.storage.DriveStorage
import casa.mignon.carry.storage.Source
import casa.mignon.carry.storage.StaleException
import casa.mignon.carry.storage.TokenSource
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import okhttp3.mockwebserver.RecordedRequest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Before
import org.junit.Test
import java.io.ByteArrayOutputStream

/**
 * Drive against a small fake of the REST API (files by id with parents, names, versions), enough to
 * check the requests Carry builds and how it reads the answers.
 */
class DriveTest {
    private lateinit var server: MockWebServer
    private val fake = FakeDrive()
    private var tokens = 0
    private lateinit var drive: DriveStorage

    @Before
    fun setUp() {
        server = MockWebServer()
        server.dispatcher = fake
        server.start()
        drive = DriveStorage(TokenSource { fresh -> tokens++; if (fresh) "fresh" else "t1" }, api = server.url("/"), sleep = {})
    }

    @After
    fun tearDown() = server.shutdown()

    @Test
    fun uploadMakesTheCarryFolderAndParents() {
        drive.upload("syncs/k/files/a.srm", Source(3) { "abc".byteInputStream() })
        val carry = fake.byName("Carry").single()
        assertEquals("root", carry.parent)
        val file = fake.byName("a.srm").single()
        assertEquals("abc", String(file.content))
        assertEquals(fake.byName("files").single().id, file.parent)
        val out = ByteArrayOutputStream()
        assertTrue(drive.download("syncs/k/files/a.srm", out))
        assertEquals("abc", out.toString())
        assertTrue(fake.requests.any { it.startsWith("POST /upload/drive/v3/files?uploadType=resumable") })
        // Overwriting the same path updates that file, no duplicate
        drive.upload("syncs/k/files/a.srm", Source(2) { "xy".byteInputStream() })
        assertEquals("xy", String(fake.byName("a.srm").single().content))
        assertEquals(1, fake.byName("Carry").size)
    }

    @Test
    fun conditionalWriteComparesVersions() {
        drive.writeText("syncs/k/state.json", "{\"rev\":0}", null)
        try {
            drive.writeText("syncs/k/state.json", "{}", null)
            fail()
        } catch (_: StaleException) {
        }
        val t = drive.readText("syncs/k/state.json")!!
        assertEquals("{\"rev\":0}", t.text)
        drive.writeText("syncs/k/state.json", "{\"rev\":1}", t.token)
        try {
            drive.writeText("syncs/k/state.json", "{\"rev\":2}", t.token)
            fail("the version moved on")
        } catch (_: StaleException) {
        }
        assertEquals("{\"rev\":1}", drive.readText("syncs/k/state.json")!!.text)
        assertNull(drive.readText("syncs/k/nope.json"))
    }

    @Test
    fun moveCopyDeleteList() {
        drive.upload("syncs/k/files/a.srm", Source(1) { "a".byteInputStream() })
        drive.move("syncs/k/files/a.srm", "syncs/k/versions/v1/a.srm")
        assertNull(drive.stat("syncs/k/files/a.srm"))
        assertEquals(1L, drive.stat("syncs/k/versions/v1/a.srm")!!.size)
        drive.copy("syncs/k/versions/v1/a.srm", "syncs/k/files/a.srm")
        assertEquals(listOf("a.srm"), drive.list("syncs/k/files")!!.map { it.name })
        assertEquals(setOf("files", "versions"), drive.list("syncs/k")!!.map { it.name }.toSet())
        assertTrue(drive.list("syncs/k")!!.all { it.folder })
        drive.delete("syncs/k")
        assertNull(drive.list("syncs/k"))
        assertNull(drive.stat("syncs/k/files/a.srm"))
    }

    @Test
    fun namesAreQuotedInQueries() {
        drive.upload("it's\\here.srm", Source(1) { "a".byteInputStream() })
        assertTrue(fake.queries.any { it.contains("name = 'it\\'s\\\\here.srm'") })
        assertEquals(1L, drive.stat("it's\\here.srm")!!.size)
    }

    @Test
    fun aRefusedTokenIsRenewedOnce() {
        fake.refuse = "t1"
        drive.upload("a.srm", Source(1) { "a".byteInputStream() })
        assertTrue(fake.requests.isNotEmpty())
        fake.refuse = "fresh"
        try {
            // Every token refused now: the second refusal is the person's to fix
            DriveStorage(TokenSource { "fresh" }, api = server.url("/"), sleep = {}).readText("x")
            fail()
        } catch (e: CarryException) {
            assertEquals(ErrorCode.AUTH, e.code)
            assertEquals("Google Drive refused the sign-in. Connect again.", e.message)
        }
    }

    @Test
    fun fullDrive() {
        fake.full = true
        try {
            drive.upload("a.srm", Source(1) { "a".byteInputStream() })
            fail()
        } catch (e: CarryException) {
            assertEquals(ErrorCode.SPACE, e.code)
            assertEquals("No space left on Google Drive.", e.message)
        }
    }

    @Test
    fun versionReadsOnlyTheVersionField() {
        drive.writeText("syncs/k/state.json", "{}", null)
        val v1 = drive.version("syncs/k/state.json")!!
        assertEquals(drive.readText("syncs/k/state.json")!!.token, v1)
        fake.requests.clear()
        assertEquals(v1, drive.version("syncs/k/state.json"))
        // Folder ids are remembered: one query for the file, no download
        assertEquals(1, fake.requests.size)
        assertTrue(fake.requests.none { it.contains("alt=media") })
        drive.writeText("syncs/k/state.json", "{\"rev\":1}", v1)
        assertTrue(drive.version("syncs/k/state.json") != v1)
        assertNull(drive.version("syncs/k/nope.json"))
        assertNull(drive.version("syncs/k"))
    }

    @Test
    fun account() {
        assertEquals("ann@example.com", drive.account())
    }

    /** Just enough of Drive v3 for Carry's requests. */
    class FakeDrive : Dispatcher() {
        class F(val id: String, var name: String, var parent: String, val folder: Boolean, var content: ByteArray = ByteArray(0), var version: Long = 1)

        private val files = LinkedHashMap<String, F>()
        private val sessions = HashMap<String, Pair<String?, JSONObject>>()
        private var next = 0
        val requests = ArrayList<String>()
        val queries = ArrayList<String>()
        @Volatile var refuse: String? = null
        @Volatile var full = false

        fun byName(n: String) = synchronized(this) { files.values.filter { it.name == n } }

        private fun json(o: Any, code: Int = 200) = MockResponse().setResponseCode(code).setBody(o.toString())
        private fun meta(f: F) = JSONObject().put("id", f.id).put("name", f.name).put("version", f.version.toString())
            .put("mimeType", if (f.folder) DriveStorage.FOLDER else "application/octet-stream").put("size", f.content.size.toString())

        @Synchronized
        override fun dispatch(request: RecordedRequest): MockResponse {
            val url = request.requestUrl!!
            requests += "${request.method} ${request.path}"
            val auth = request.getHeader("Authorization")
            if (refuse != null && auth == "Bearer $refuse") return MockResponse().setResponseCode(401)
            val seg = url.pathSegments
            val body = request.body.readByteArray()
            fun newId() = "id${++next}"
            return when {
                seg == listOf("drive", "v3", "about") -> json(JSONObject().put("user", JSONObject().put("emailAddress", "ann@example.com")))
                seg == listOf("drive", "v3", "files") && request.method == "GET" -> {
                    val q = url.queryParameter("q")!!
                    queries += q
                    val parent = Regex("'((?:[^'\\\\]|\\\\.)*)' in parents").find(q)!!.groupValues[1]
                    val name = Regex("name = '((?:[^'\\\\]|\\\\.)*)'").find(q)?.groupValues?.get(1)
                        ?.replace("\\'", "'")?.replace("\\\\", "\\")
                    val hits = files.values.filter { it.parent == parent && (name == null || it.name == name) }
                    json(JSONObject().put("files", JSONArray(hits.map { meta(it) })))
                }
                seg == listOf("drive", "v3", "files") && request.method == "POST" -> {
                    val m = JSONObject(String(body))
                    val f = F(newId(), m.getString("name"), m.getJSONArray("parents").getString(0), m.optString("mimeType") == DriveStorage.FOLDER)
                    files[f.id] = f
                    json(JSONObject().put("id", f.id))
                }
                seg.size == 5 && seg[0] == "drive" && seg[4] == "copy" -> {
                    val src = files[seg[3]] ?: return MockResponse().setResponseCode(404)
                    val m = JSONObject(String(body))
                    val f = F(newId(), m.getString("name"), m.getJSONArray("parents").getString(0), false, src.content.copyOf())
                    files[f.id] = f
                    json(JSONObject().put("id", f.id))
                }
                seg.size == 4 && seg[0] == "drive" -> {
                    val f = files[seg[3]] ?: return MockResponse().setResponseCode(404)
                    when (request.method) {
                        "GET" -> if (url.queryParameter("alt") == "media") MockResponse().setBody(okio.Buffer().write(f.content)) else json(meta(f))
                        "DELETE" -> {
                            fun drop(id: String) {
                                files.values.filter { it.parent == id }.map { it.id }.forEach { drop(it) }
                                files.remove(id)
                            }
                            drop(f.id)
                            MockResponse().setResponseCode(204)
                        }
                        "PATCH" -> {
                            url.queryParameter("removeParents")?.let { f.parent = url.queryParameter("addParents")!! }
                            JSONObject(String(body)).optString("name").takeIf { it.isNotEmpty() }?.let { f.name = it }
                            f.version++
                            json(JSONObject().put("id", f.id))
                        }
                        else -> MockResponse().setResponseCode(405)
                    }
                }
                seg.take(4) == listOf("upload", "drive", "v3", "files") -> {
                    if (full) return json("""{"error":{"errors":[{"reason":"storageQuotaExceeded"}]}}""", 403)
                    val id = seg.getOrNull(4)
                    when (url.queryParameter("uploadType")) {
                        "resumable" -> {
                            val s = "s${++next}"
                            sessions[s] = id to JSONObject(String(body))
                            MockResponse().setHeader("Location", url.newBuilder().encodedPath("/session/$s").query(null).build().toString())
                        }
                        "multipart" -> {
                            val text = String(body)
                            val m = JSONObject(text.substring(text.indexOf('{'), text.indexOf('}') + 1))
                            val content = text.split("\r\n\r\n")[2].substringBefore("\r\n--")
                            val f = F(newId(), m.getString("name"), m.getJSONArray("parents").getString(0), false, content.toByteArray())
                            files[f.id] = f
                            json(JSONObject().put("id", f.id))
                        }
                        "media" -> {
                            val f = files[id] ?: return MockResponse().setResponseCode(404)
                            f.content = body
                            f.version++
                            json(JSONObject().put("id", f.id))
                        }
                        else -> MockResponse().setResponseCode(400)
                    }
                }
                seg.size == 2 && seg[0] == "session" -> {
                    val (id, m) = sessions.remove(seg[1]) ?: return MockResponse().setResponseCode(404)
                    val f = if (id == null) {
                        F(newId(), m.getString("name"), m.getJSONArray("parents").getString(0), false).also { files[it.id] = it }
                    } else {
                        files[id]!!
                    }
                    f.content = body
                    f.version++
                    json(JSONObject().put("id", f.id))
                }
                else -> MockResponse().setResponseCode(404)
            }
        }
    }
}
