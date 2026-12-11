package casa.mignon.carry.storage

import java.io.FilterInputStream
import java.io.InputStream
import java.io.OutputStream

/**
 * One speed limit for every transfer together, up and down (docs/options.md §4): a token bucket
 * holding at most one second of bytes. [rate] in bytes per second, 0 for none; it can change while
 * transfers run (Settings).
 */
class TokenBucket(
    @Volatile var rate: Long,
    private val clock: () -> Long = System::nanoTime,
    private val sleep: (Long) -> Unit = { Thread.sleep(it) },
) {
    private var tokens = 0.0
    private var last = clock()

    /** Waits until [n] bytes may go. */
    fun take(n: Int) {
        var left = n.toLong()
        while (left > 0) {
            val r = rate
            if (r <= 0) return
            val wait: Long
            synchronized(this) {
                val now = clock()
                tokens = minOf(r.toDouble(), tokens + (now - last) / 1e9 * r)
                last = now
                // Bigger pieces than the burst go through in burst-sized bites
                val want = minOf(left, r).toDouble()
                if (tokens >= want) {
                    tokens -= want
                    left -= want.toLong()
                    wait = 0
                } else {
                    wait = ((want - tokens) / r * 1000).toLong().coerceAtLeast(1)
                }
            }
            if (wait > 0) sleep(wait)
        }
    }
}

/** The storage with every byte up and down going through [bucket]. */
class LimitedStorage(private val inner: Storage, private val bucket: TokenBucket) : Storage by inner {
    override fun download(path: String, out: OutputStream): Boolean = inner.download(path, object : OutputStream() {
        override fun write(b: Int) {
            bucket.take(1)
            out.write(b)
        }

        override fun write(b: ByteArray, off: Int, len: Int) {
            bucket.take(len)
            out.write(b, off, len)
        }

        override fun flush() = out.flush()
    })

    override fun upload(path: String, source: Source) = inner.upload(path, Source(source.size) { Metered(source.open(), bucket) })

    override fun readText(path: String) = readBytes(path)
    override fun writeText(path: String, text: String, token: String?) = writeBytes(path, text.toByteArray(Charsets.UTF_8), token)

    private class Metered(s: InputStream, private val bucket: TokenBucket) : FilterInputStream(s) {
        override fun read(): Int {
            bucket.take(1)
            return super.read()
        }

        override fun read(b: ByteArray, off: Int, len: Int): Int {
            // Small reads keep the flow smooth at low limits
            val n = super.read(b, off, minOf(len, 16 * 1024))
            if (n > 0) bucket.take(n)
            return n
        }
    }
}
