package casa.mignon.carry

import casa.mignon.carry.core.CarryException
import casa.mignon.carry.core.ErrorCode
import casa.mignon.carry.storage.NextcloudLogin
import casa.mignon.carry.storage.NextcloudStorage
import casa.mignon.carry.storage.Source
import casa.mignon.carry.storage.StaleException
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Before
import org.junit.Test
import java.io.ByteArrayOutputStream

class NextcloudTest {
    private lateinit var server: MockWebServer
    private lateinit var nc: NextcloudStorage
    private val root = "/cloud/remote.php/dav/files/ann%20b/Carry"

    @Before
    fun setUp() {
        server = MockWebServer()
        server.start()
        nc = NextcloudStorage(server.url("/cloud/").toString(), "ann b", "secret", sleep = {})
    }

    @After
    fun tearDown() = server.shutdown()

    private fun enqueue(code: Int, body: String = "", vararg headers: Pair<String, String>) {
        val r = MockResponse().setResponseCode(code).setBody(body)
        headers.forEach { r.setHeader(it.first, it.second) }
        server.enqueue(r)
    }

    @Test
    fun downloadsWithBasicAuthAndEncodedPaths() {
        enqueue(200, "save")
        val out = ByteArrayOutputStream()
        assertTrue(nc.download("syncs/k/files/SNES/Chrono Trigger.srm", out))
        assertEquals("save", out.toString())
        val r = server.takeRequest()
        assertEquals("GET", r.method)
        assertEquals("$root/syncs/k/files/SNES/Chrono%20Trigger.srm", r.path)
        assertEquals(okhttp3.Credentials.basic("ann b", "secret"), r.getHeader("Authorization"))
        enqueue(404)
        assertFalse(nc.download("nope", ByteArrayOutputStream()))
    }

    @Test
    fun uploadMakesOnlyTheMissingFolders() {
        // PUT: missing folder; MKCOL files/: its parent is missing too; MKCOL k/: syncs/ is there
        enqueue(409)
        enqueue(409)
        enqueue(201)
        enqueue(201)
        enqueue(201)
        nc.upload("syncs/k/files/a.srm", Source(3) { "abc".byteInputStream() })
        val reqs = (1..5).map { server.takeRequest() }
        assertEquals(listOf("PUT", "MKCOL", "MKCOL", "MKCOL", "PUT"), reqs.map { it.method })
        assertEquals(listOf("$root/syncs/k/files/", "$root/syncs/k/", "$root/syncs/k/files/"), reqs.subList(1, 4).map { it.path })
        assertEquals("abc", reqs[4].body.readUtf8())
        // Known folders aren't made again
        enqueue(201)
        nc.upload("syncs/k/files/b.srm", Source(1) { "b".byteInputStream() })
        assertEquals("PUT", server.takeRequest().method)
        // A new folder deep down: one MKCOL, not the whole path again
        enqueue(409)
        enqueue(201)
        enqueue(201)
        nc.upload("syncs/k/files/title/c.srm", Source(1) { "c".byteInputStream() })
        assertEquals(listOf("PUT", "MKCOL", "PUT"), (1..3).map { server.takeRequest().method })
    }

    @Test
    fun anUploadRefusedBesideAnotherIsTriedAgain() {
        enqueue(403)
        enqueue(423)
        enqueue(201)
        nc.upload("a.srm", Source(3) { "abc".byteInputStream() })
        repeat(3) { assertEquals("abc", server.takeRequest().body.readUtf8()) }
        repeat(3) { enqueue(403) }
        try {
            nc.upload("a.srm", Source(3) { "abc".byteInputStream() })
            fail()
        } catch (e: CarryException) {
            assertEquals(ErrorCode.IO, e.code)
        }
    }

    @Test
    fun aRefusedWriteOverWhatWasReadStartsAgain() {
        enqueue(423)
        try {
            nc.writeText("state.json", "{}", "\"e1\"")
            fail()
        } catch (_: StaleException) {
        }
        assertEquals("never sent again as is", 1, server.requestCount)
    }

    @Test
    fun conditionalWritesUseEtags() {
        enqueue(200, """{"rev":1}""", "ETag" to "\"e1\"")
        val t = nc.readText("syncs/k/state.json")!!
        assertEquals("\"e1\"", t.token)
        server.takeRequest()
        enqueue(204)
        nc.writeText("syncs/k/state.json", "{}", t.token)
        assertEquals("\"e1\"", server.takeRequest().getHeader("If-Match"))
        enqueue(412)
        try {
            nc.writeText("syncs/k/state.json", "{}", t.token)
            fail()
        } catch (_: StaleException) {
        }
        server.takeRequest()
        enqueue(201)
        nc.writeText("carry.json", "{}", null)
        assertEquals("*", server.takeRequest().getHeader("If-None-Match"))
        enqueue(404)
        assertNull(nc.readText("carry.json"))
    }

    @Test
    fun everyConditionalWriteMovesTheMtimeOn() {
        var now = 1_765_400_000_500L
        val nc = NextcloudStorage(server.url("/cloud/").toString(), "ann b", "secret", sleep = {}, clock = { now })
        // Read with a Last-Modified ahead of the clock (another device's clock is ahead)
        enqueue(200, "{}", "ETag" to "\"e1\"", "Last-Modified" to "Wed, 10 Dec 2025 20:53:30 GMT")
        val t = nc.readText("syncs/k/state.json")!!
        val r = server.takeRequest()
        assertEquals("identity", r.getHeader("Accept-Encoding"))
        enqueue(204)
        nc.writeText("syncs/k/state.json", "{}", t.token)
        // 20:53:30 UTC is 1765400010: one second after it, not the clock's 1765400000
        assertEquals("1765400011", server.takeRequest().getHeader("X-OC-MTime"))
        // A second write in the same second still moves on
        enqueue(204)
        nc.writeText("syncs/k/state.json", "{}", "\"e2\"")
        assertEquals("1765400012", server.takeRequest().getHeader("X-OC-MTime"))
        // A new file: the clock
        now += 3_600_000
        enqueue(201)
        nc.writeText("carry.json", "{}", null)
        assertEquals("1765403600", server.takeRequest().getHeader("X-OC-MTime"))
        enqueue(200, "x")
        nc.download("a", ByteArrayOutputStream())
        assertEquals("identity", server.takeRequest().getHeader("Accept-Encoding"))
    }

    @Test
    fun movesWithDestination() {
        enqueue(201)
        assertTrue(nc.move("syncs/k/files/a b", "syncs/k/versions/v1/a b"))
        val r = server.takeRequest()
        assertEquals("MOVE", r.method)
        assertEquals(server.url("$root/syncs/k/versions/v1/a%20b").toString(), r.getHeader("Destination"))
        assertEquals("T", r.getHeader("Overwrite"))
        // Missing parent folder: made, then the move again
        enqueue(409)
        enqueue(201)
        enqueue(201)
        nc.copy("x", "v/x")
        // COPY, MKCOL Carry/v/, COPY again
        assertEquals(listOf("COPY", "MKCOL", "COPY"), (1..3).map { server.takeRequest().method })
        // A file already gone: nothing to move
        enqueue(404)
        assertFalse(nc.move("gone", "v/gone"))
    }

    @Test
    fun listsAndStats() {
        val xml = """<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:oc="http://owncloud.org/ns">
 <d:response><d:href>$root/syncs/k/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat></d:response>
 <d:response><d:href>$root/syncs/k/state.json</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>42</d:getcontentlength></d:prop></d:propstat></d:response>
 <d:response><d:href>$root/syncs/k/My%20Saves/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat></d:response>
</d:multistatus>"""
        server.enqueue(MockResponse().setResponseCode(207).setBody(xml))
        val items = nc.list("syncs/k")!!
        assertEquals(listOf("state.json" to 42L, "My Saves" to 0L), items.map { it.name to it.size })
        assertEquals(listOf(false, true), items.map { it.folder })
        val r = server.takeRequest()
        assertEquals("PROPFIND", r.method)
        assertEquals("1", r.getHeader("Depth"))
        enqueue(404)
        assertNull(nc.stat("nope"))
    }

    @Test
    fun versionIsADepthZeroPropfindForTheEtag() {
        val xml = """<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:">
 <d:response><d:href>$root/syncs/k/state.json</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>42</d:getcontentlength><d:getetag>"abc123"</d:getetag></d:prop></d:propstat></d:response>
</d:multistatus>"""
        server.enqueue(MockResponse().setResponseCode(207).setBody(xml))
        assertEquals("\"abc123\"", nc.version("syncs/k/state.json"))
        val r = server.takeRequest()
        assertEquals("PROPFIND", r.method)
        assertEquals("0", r.getHeader("Depth"))
        assertEquals("$root/syncs/k/state.json", r.path)
        assertTrue(r.body.readUtf8().contains("getetag"))
        enqueue(404)
        assertNull(nc.version("syncs/gone/state.json"))
    }

    @Test
    fun errorsForPeople() {
        enqueue(401)
        assertCode(ErrorCode.AUTH, "Nextcloud refused the sign-in. Connect again.") { nc.readText("carry.json") }
        enqueue(507)
        assertCode(ErrorCode.SPACE, "No space left on Nextcloud.") { nc.upload("a", Source(1) { "a".byteInputStream() }) }
        repeat(3) { enqueue(503) }
        assertCode(ErrorCode.OFFLINE, "Nextcloud can't be reached.") { nc.readText("carry.json") }
        // A busy server once, then fine: retried
        enqueue(503)
        enqueue(200, "{}", "ETag" to "x")
        assertEquals("{}", nc.readText("carry.json")!!.text)
        server.shutdown()
        assertCode(ErrorCode.OFFLINE, "Nextcloud can't be reached.") { nc.readText("carry.json") }
    }

    @Test
    fun loginFlowV2() {
        val login = NextcloudLogin(userAgent = "Carry (Pixel)", sleep = {})
        val base = server.url("/cloud/")
        enqueue(200, """{"poll":{"token":"tok","endpoint":"${server.url("/cloud/login/v2/poll")}"},"login":"https://x/login/v2/flow/abc"}""")
        val start = login.start(base)
        assertEquals("https://x/login/v2/flow/abc", start.login)
        val r = server.takeRequest()
        assertEquals("POST", r.method)
        assertEquals("/cloud/index.php/login/v2", r.path)
        assertEquals("Carry (Pixel)", r.getHeader("User-Agent"))
        enqueue(404)
        enqueue(404)
        enqueue(200, """{"server":"https://cloud.example.com","loginName":"ann","appPassword":"app-pw"}""")
        var waited = 0
        val acc = login.await(start, wait = { waited++ })
        assertEquals("ann", acc.loginName)
        assertEquals("app-pw", acc.appPassword)
        assertEquals(2, waited)
        server.takeRequest()
        assertEquals("token=tok", server.takeRequest().body.readUtf8())
    }

    @Test
    fun loginGivesUpAfterTenMinutes() {
        val login = NextcloudLogin(sleep = {})
        var now = 0L
        repeat(400) { enqueue(404) }
        val start = NextcloudLogin.Start("l", server.url("/poll").toString(), "t")
        try {
            login.await(start, clock = { now }, wait = { now += it })
            fail()
        } catch (e: CarryException) {
            assertEquals(ErrorCode.CANCELLED, e.code)
        }
    }

    @Test
    fun serverAddresses() {
        assertEquals("https://cloud.example.com/", NextcloudLogin.serverUrl("cloud.example.com", false).toString())
        assertEquals("https://e.com/nextcloud/", NextcloudLogin.serverUrl(" https://e.com/nextcloud ", false).toString())
        assertEquals("http://10.0.2.2:8088/", NextcloudLogin.serverUrl("http://10.0.2.2:8088", true).toString())
        assertCode(ErrorCode.IO, "Carry only connects to https servers.") { NextcloudLogin.serverUrl("http://e.com", true) }
        assertCode(ErrorCode.IO, "Carry only connects to https servers.") { NextcloudLogin.serverUrl("http://localhost", false) }
    }

    private fun assertCode(code: ErrorCode, message: String, f: () -> Unit) {
        try {
            f()
            fail("no error")
        } catch (e: CarryException) {
            assertEquals(code, e.code)
            assertEquals(message, e.message)
        }
    }
}
