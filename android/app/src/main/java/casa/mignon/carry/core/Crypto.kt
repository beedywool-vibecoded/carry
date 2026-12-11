package casa.mignon.carry.core

import java.io.ByteArrayOutputStream
import java.io.FilterInputStream
import java.io.InputStream
import java.io.OutputStream
import java.nio.ByteBuffer
import java.security.GeneralSecurityException
import java.security.SecureRandom
import java.util.Base64
import javax.crypto.Cipher
import javax.crypto.Mac
import javax.crypto.SecretKeyFactory
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.PBEKeySpec
import javax.crypto.spec.SecretKeySpec

/** carry.json `syncs[].crypto` (docs/options.md §7). */
data class CryptoInfo(val v: Int, val iter: Int, val salt: ByteArray, val key: ByteArray) {
    fun toJson(): org.json.JSONObject = org.json.JSONObject()
        .put("v", v).put("iter", iter)
        .put("salt", Base64.getEncoder().encodeToString(salt))
        .put("key", Base64.getEncoder().encodeToString(key))

    override fun equals(other: Any?) = other is CryptoInfo && v == other.v && iter == other.iter &&
        salt.contentEquals(other.salt) && key.contentEquals(other.key)

    override fun hashCode() = key.contentHashCode()

    companion object {
        fun parse(o: org.json.JSONObject?): CryptoInfo? {
            o ?: return null
            return runCatching {
                CryptoInfo(o.getInt("v"), o.getInt("iter"), Base64.getDecoder().decode(o.getString("salt")), Base64.getDecoder().decode(o.getString("key")))
            }.getOrNull() ?: CryptoInfo(0, 0, ByteArray(0), ByteArray(0))
        }
    }
}

/**
 * Encrypted syncs, byte for byte as spec/crypto.mjs (spec/fixtures/crypto.json): the passphrase's
 * key by PBKDF2, the folder key wrapped with AES-256-GCM, HMAC sub-keys for content and names, and
 * blobs sealed in 64 KiB AES-GCM chunks, streamed both ways.
 */
object Crypto {
    const val ITER = 600_000
    const val CHUNK = 65536
    const val TAG = 16
    private const val STEP = CHUNK + TAG
    private val MAGIC = "CRY1".toByteArray()
    const val HEADER = 12
    private val KEY_AAD = "carry-key-v1".toByteArray()
    private val random = SecureRandom()

    fun randomBytes(n: Int) = ByteArray(n).also { random.nextBytes(it) }

    /** PBKDF2-HMAC-SHA256: slow on purpose (600000 rounds), never on the main thread. */
    fun kek(passphrase: String, salt: ByteArray, iter: Int): ByteArray {
        // PBEKeySpec takes chars and encodes them as UTF-8 for HMAC on Android and Java 8+
        val spec = PBEKeySpec(passphrase.toCharArray(), salt, iter, 256)
        return try {
            SecretKeyFactory.getInstance("PBKDF2WithHmacSHA256").generateSecret(spec).encoded
        } finally {
            spec.clearPassword()
        }
    }

    private fun gcm(mode: Int, key: ByteArray, nonce: ByteArray, aad: ByteArray): Cipher =
        Cipher.getInstance("AES/GCM/NoPadding").apply {
            init(mode, SecretKeySpec(key, "AES"), GCMParameterSpec(TAG * 8, nonce))
            updateAAD(aad)
        }

    fun wrapKey(k: ByteArray, kek: ByteArray, nonce: ByteArray = randomBytes(12)): ByteArray =
        nonce + gcm(Cipher.ENCRYPT_MODE, kek, nonce, KEY_AAD).doFinal(k)

    /** The folder key, or null for a wrong passphrase. */
    fun unwrapKey(wrapped: ByteArray, kek: ByteArray): ByteArray? = try {
        gcm(Cipher.DECRYPT_MODE, kek, wrapped.copyOfRange(0, 12), KEY_AAD).doFinal(wrapped, 12, wrapped.size - 12)
    } catch (_: GeneralSecurityException) {
        null
    }

    /** A new folder key and the `crypto` that carries it, for [passphrase]. */
    fun create(passphrase: String, iter: Int = ITER): Pair<ByteArray, CryptoInfo> {
        val k = randomBytes(32)
        return k to wrap(k, passphrase, iter)
    }

    fun wrap(k: ByteArray, passphrase: String, iter: Int = ITER): CryptoInfo {
        val salt = randomBytes(16)
        return CryptoInfo(1, iter, salt, wrapKey(k, kek(passphrase, salt, iter)))
    }

    fun hmac(key: ByteArray, data: ByteArray): ByteArray = Mac.getInstance("HmacSHA256").run {
        init(SecretKeySpec(key, "HmacSHA256"))
        doFinal(data)
    }

    /** The content and name sub-keys of a folder key. */
    class Keys(k: ByteArray) {
        val content: ByteArray = hmac(k, "carry-content".toByteArray())
        val name: ByteArray = hmac(k, "carry-name".toByteArray())

        /** `<h[0:2]>/<h>`: where a path lives under files/ and versions/<id>/ */
        fun stored(path: String): String {
            val h = Hex.of(hmac(name, path.toByteArray(Charsets.UTF_8))).substring(0, 40)
            return h.substring(0, 2) + "/" + h
        }
    }

    private fun nonce(prefix: ByteArray, i: Int) = ByteBuffer.allocate(12).put(prefix).putInt(i).array()
    private fun aad(last: Boolean) = "carry-v1".toByteArray() + byteArrayOf(if (last) 1 else 0)

    /** Sealed size of a plain file of [n] bytes. */
    fun sealedSize(n: Long): Long = HEADER + n + TAG * maxOf(1L, (n + CHUNK - 1) / CHUNK)

    /** Plain size of a sealed blob of [n] bytes (what a listing of the storage shows). */
    fun plainSize(n: Long): Long {
        if (n < HEADER + TAG) return 0
        val body = n - HEADER
        return body - TAG * ((body + STEP - 1) / STEP)
    }

    /** Seals [plain] as it is read: `CRY1` ‖ prefix ‖ chunks, the last one flagged. */
    class SealingInputStream(plain: InputStream, private val kc: ByteArray, private val prefix: ByteArray = randomBytes(8)) :
        FilterInputStream(plain) {
        private var out = MAGIC + prefix
        private var pos = 0
        private var index = 0
        private var done = false
        /** One plain byte read ahead: says whether the chunk just read is the last */
        private var ahead = -1

        private fun fill(): Boolean {
            if (done) return false
            val buf = ByteArrayOutputStream(CHUNK)
            if (ahead >= 0) buf.write(ahead)
            val tmp = ByteArray(8192)
            while (buf.size() < CHUNK) {
                val n = `in`.read(tmp, 0, minOf(tmp.size, CHUNK - buf.size()))
                if (n < 0) break
                buf.write(tmp, 0, n)
            }
            ahead = if (buf.size() == CHUNK) `in`.read() else -1
            val last = ahead < 0
            out = gcm(Cipher.ENCRYPT_MODE, kc, nonce(prefix, index++), aad(last)).doFinal(buf.toByteArray())
            pos = 0
            if (last) done = true
            return true
        }

        override fun read(): Int {
            val b = ByteArray(1)
            return if (read(b, 0, 1) < 0) -1 else b[0].toInt() and 0xff
        }

        override fun read(b: ByteArray, off: Int, len: Int): Int {
            if (len == 0) return 0
            while (pos >= out.size) if (!fill()) return -1
            val n = minOf(len, out.size - pos)
            System.arraycopy(out, pos, b, off, n)
            pos += n
            return n
        }

        override fun available() = out.size - pos
        override fun markSupported() = false
        override fun skip(n: Long): Long = throw UnsupportedOperationException()
    }

    /**
     * Opens a sealed blob as it is written into it, writing the plain bytes to [plain]. A chunk is
     * only opened once the next byte (or the end) says whether it is the last: a cut or reordered
     * blob fails authentication instead of looking whole.
     */
    class OpeningOutputStream(private val kc: ByteArray, private val plain: OutputStream) : OutputStream() {
        private val header = ByteArrayOutputStream(HEADER)
        private var prefix: ByteArray? = null
        private val buf = ByteArray(STEP + 1)
        private var fill = 0
        private var index = 0
        private var closed = false

        override fun write(b: Int) = write(byteArrayOf(b.toByte()), 0, 1)

        override fun write(b: ByteArray, off: Int, len: Int) {
            var o = off
            var l = len
            while (l > 0) {
                if (prefix == null) {
                    val n = minOf(l, HEADER - header.size())
                    header.write(b, o, n)
                    o += n
                    l -= n
                    if (header.size() == HEADER) {
                        val h = header.toByteArray()
                        if (!h.copyOfRange(0, 4).contentEquals(MAGIC)) throw CryptoException()
                        prefix = h.copyOfRange(4, 12)
                    }
                    continue
                }
                val n = minOf(l, buf.size - fill)
                System.arraycopy(b, o, buf, fill, n)
                fill += n
                o += n
                l -= n
                if (fill == buf.size) {
                    // A whole chunk and one byte more: that chunk isn't the last
                    open(buf.copyOfRange(0, STEP), false)
                    buf[0] = buf[STEP]
                    fill = 1
                }
            }
        }

        private fun open(sealed: ByteArray, last: Boolean) {
            val p = try {
                gcm(Cipher.DECRYPT_MODE, kc, nonce(prefix!!, index++), aad(last)).doFinal(sealed)
            } catch (e: GeneralSecurityException) {
                throw CryptoException(e)
            }
            plain.write(p)
        }

        override fun flush() = plain.flush()

        override fun close() {
            if (closed) return
            closed = true
            if (prefix == null || fill < TAG) throw CryptoException()
            open(buf.copyOfRange(0, fill), true)
            plain.flush()
        }
    }

    fun seal(kc: ByteArray, plain: ByteArray, prefix: ByteArray = randomBytes(8)): ByteArray =
        SealingInputStream(plain.inputStream(), kc, prefix).use { it.readBytes() }

    fun open(kc: ByteArray, sealed: ByteArray): ByteArray {
        val out = ByteArrayOutputStream()
        OpeningOutputStream(kc, out).use { it.write(sealed) }
        return out.toByteArray()
    }
}

/**
 * A blob that isn't what this folder key sealed (damaged, cut, or another key). Not an IOException
 * on purpose: the HTTP layer reads those as a lost connection.
 */
class CryptoException(cause: Throwable? = null) : RuntimeException("not a sealed blob of this folder", cause)
