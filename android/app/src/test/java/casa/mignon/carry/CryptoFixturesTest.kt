package casa.mignon.carry

import casa.mignon.carry.core.CarryException
import casa.mignon.carry.core.Crypto
import casa.mignon.carry.core.CryptoException
import casa.mignon.carry.core.CryptoInfo
import casa.mignon.carry.core.Hex
import casa.mignon.carry.core.Layout
import casa.mignon.carry.core.SealedStorage
import casa.mignon.carry.storage.Source
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.io.ByteArrayOutputStream
import java.security.MessageDigest

/** spec/fixtures/crypto.json (made by spec/crypto.mjs): every vector, then round trips. */
class CryptoFixturesTest {
    private val f = JSONObject(repoFile("spec/fixtures/crypto.json").readText())
    private fun hex(k: String): ByteArray = f.getString(k).chunked(2).map { it.toInt(16).toByte() }.toByteArray()
    private fun plain(n: Int) = ByteArray(n) { (it % 251).toByte() }
    private fun sha(b: ByteArray) = Hex.of(MessageDigest.getInstance("SHA-256").digest(b))
    private val key get() = hex("key")
    private val kc get() = Crypto.Keys(key).content

    @Test
    fun keyDerivationAndWrap() {
        val kek = Crypto.kek(f.getString("passphrase"), hex("salt"), f.getInt("iter"))
        assertEquals(f.getString("kek"), Hex.of(kek))
        assertEquals(f.getString("wrapped"), Hex.of(Crypto.wrapKey(key, kek, hex("wrapNonce"))))
        assertArrayEquals(key, Crypto.unwrapKey(hex("wrapped"), kek))
        val wrong = Crypto.kek("correct horse battery staple", hex("salt"), f.getInt("iter"))
        assertNull("a wrong passphrase opens nothing", Crypto.unwrapKey(hex("wrapped"), wrong))
    }

    @Test
    fun subKeysAndNames() {
        val k = Crypto.Keys(key)
        assertEquals(f.getString("contentKey"), Hex.of(k.content))
        assertEquals(f.getString("nameKey"), Hex.of(k.name))
        val names = f.getJSONArray("names")
        for (i in 0 until names.length()) {
            val n = names.getJSONObject(i)
            assertEquals(n.getString("path"), n.getString("stored"), k.stored(n.getString("path")))
        }
    }

    @Test
    fun blobsDecryptAndSealTheSame() {
        val blobs = f.getJSONArray("blobs")
        assertEquals(4, blobs.length())
        for (i in 0 until blobs.length()) {
            val b = blobs.getJSONObject(i)
            val len = b.getInt("len")
            val p = plain(len)
            val sealed = Crypto.seal(kc, p, hex("prefix"))
            assertEquals("size of $len", b.getLong("size"), sealed.size.toLong())
            assertEquals("sealed size of $len", b.getLong("size"), Crypto.sealedSize(len.toLong()))
            assertEquals("plain size of $len", len.toLong(), Crypto.plainSize(b.getLong("size")))
            assertEquals("sha256 of $len", b.getString("sha256"), sha(sealed))
            if (b.has("blob")) assertEquals(b.getString("blob"), Hex.of(sealed))
            assertArrayEquals("open $len", p, Crypto.open(kc, sealed))
        }
    }

    @Test
    fun streamsInOddPieces() {
        for (len in listOf(0, 1, 65535, 65536, 65537, 200_000)) {
            val p = plain(len)
            val sealed = Crypto.seal(kc, p)
            // Written to the opener a few bytes at a time, across chunk edges
            val out = ByteArrayOutputStream()
            Crypto.OpeningOutputStream(kc, out).use { o ->
                var i = 0
                while (i < sealed.size) {
                    val n = minOf(7777, sealed.size - i)
                    o.write(sealed, i, n)
                    i += n
                }
            }
            assertArrayEquals("$len", p, out.toByteArray())
        }
    }

    @Test
    fun aCutOrChangedBlobIsRefused() {
        val sealed = Crypto.seal(kc, plain(70_000))
        val cut = sealed.copyOfRange(0, 12 + 65536 + 16)
        for (bad in listOf(cut, sealed.copyOf().also { it[100] = (it[100] + 1).toByte() })) {
            try {
                Crypto.open(kc, bad)
                fail("opened a damaged blob")
            } catch (_: CryptoException) {
            }
        }
    }

    @Test
    fun cryptoJsonRoundTrips() {
        val (k, info) = Crypto.create("a long passphrase", iter = 1000)
        val again = CryptoInfo.parse(info.toJson())!!
        assertEquals(info, again)
        assertArrayEquals(k, Crypto.unwrapKey(again.key, Crypto.kek("a long passphrase", again.salt, again.iter)))
    }

    @Test
    fun sealedStorageHidesNamesAndContent() {
        val raw = MemoryStorage()
        val s = SealedStorage(raw, "abc", key)
        s.upload(Layout.file("abc", "deep/in/a folder/Ünïcode ✓.sav"), Source(5) { "hello".byteInputStream() })
        s.writeText(Layout.state("abc"), """{"rev":1}""", null)
        val stored = Layout.file("abc", Crypto.Keys(key).stored("deep/in/a folder/Ünïcode ✓.sav"))
        assertTrue(raw.files.keys.toString(), stored in raw.files)
        assertFalse(raw.files.keys.any { "Ünïcode" in it })
        assertFalse(String(raw.files[Layout.state("abc")]!!).contains("rev"))
        assertEquals("""{"rev":1}""", s.readText(Layout.state("abc"))!!.text)
        val out = ByteArrayOutputStream()
        assertTrue(s.download(Layout.file("abc", "deep/in/a folder/Ünïcode ✓.sav"), out))
        assertEquals("hello", out.toString())
        assertEquals(5L, s.stat(Layout.file("abc", "deep/in/a folder/Ünïcode ✓.sav"))!!.size)
        // Moved into a version: same stored name under versions/<id>/
        assertTrue(s.move(Layout.file("abc", "deep/in/a folder/Ünïcode ✓.sav"), Layout.versionFile("abc", "v1", "deep/in/a folder/Ünïcode ✓.sav")))
        assertTrue(raw.files.keys.any { it.startsWith(Layout.versionDir("abc", "v1") + "/3c/") })
        // Another key can't read it
        try {
            SealedStorage(raw, "abc", ByteArray(32)).readText(Layout.state("abc"))
            fail("read with another key")
        } catch (e: CarryException) {
            assertTrue(e.message!!.contains("can't be decrypted"))
        }
    }
}
