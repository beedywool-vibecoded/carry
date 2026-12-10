package casa.mignon.carry.storage

import casa.mignon.carry.core.CarryException
import casa.mignon.carry.core.ErrorCode
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody
import okhttp3.Response
import okio.BufferedSink
import okio.source
import java.io.IOException
import java.util.concurrent.TimeUnit

/** The messages of docs/sync.md, per storage. */
object Messages {
    fun offline(k: StorageKind) = "${k.label} can't be reached."
    fun auth(k: StorageKind) = "${k.label} refused the sign-in. Connect again."
    fun space(k: StorageKind) = "No space left on ${k.label}."
    fun io(k: StorageKind) = "Something went wrong with ${k.label}. Try again."
}

/**
 * One request with the retries a phone on a flaky network needs: a dropped connection or a busy
 * server (429, 502 to 504) is tried again twice, a little later each time. Anything else goes to
 * the caller's handler; [fail] turns a status into the error people see.
 */
internal class Http(
    private val client: OkHttpClient,
    private val kind: StorageKind,
    private val sleep: (Long) -> Unit = { Thread.sleep(it) },
) {
    fun <T> call(request: () -> Request, handle: (Response) -> T): T {
        var attempt = 0
        while (true) {
            attempt++
            val response = try {
                client.newCall(request()).execute()
            } catch (e: IOException) {
                if (attempt < ATTEMPTS) {
                    sleep(BACKOFF_MS * attempt)
                    continue
                }
                throw CarryException(ErrorCode.OFFLINE, Messages.offline(kind), e)
            }
            if (response.code in RETRY && attempt < ATTEMPTS) {
                response.close()
                sleep(BACKOFF_MS * attempt)
                continue
            }
            try {
                return response.use(handle)
            } catch (e: IOException) {
                throw CarryException(ErrorCode.OFFLINE, Messages.offline(kind), e)
            }
        }
    }

    /** The error for an unexpected status. [quota] says the storage reported itself full. */
    fun fail(r: Response, quota: Boolean = false): Nothing {
        val code = r.code
        throw when {
            code == 401 -> CarryException(ErrorCode.AUTH, Messages.auth(kind))
            code == 507 || quota -> CarryException(ErrorCode.SPACE, Messages.space(kind))
            code in RETRY -> CarryException(ErrorCode.OFFLINE, Messages.offline(kind))
            else -> CarryException(ErrorCode.IO, Messages.io(kind), IOException("HTTP $code ${r.request.method} ${r.request.url.encodedPath}"))
        }
    }

    companion object {
        const val ATTEMPTS = 3
        const val BACKOFF_MS = 1500L
        val RETRY = setOf(429, 502, 503, 504)

        fun client(): OkHttpClient = OkHttpClient.Builder()
            .connectTimeout(20, TimeUnit.SECONDS)
            .readTimeout(60, TimeUnit.SECONDS)
            .writeTimeout(60, TimeUnit.SECONDS)
            .followRedirects(false)
            .build()
    }
}

/** A request body streamed from a [Source] (opened again if the request is retried). */
internal fun Source.body(type: String = "application/octet-stream"): RequestBody = object : RequestBody() {
    override fun contentType() = type.toMediaType()
    override fun contentLength() = size
    override fun writeTo(sink: BufferedSink) {
        open().source().use { sink.writeAll(it) }
    }
}
