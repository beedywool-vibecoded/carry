package casa.mignon.carry.storage

import casa.mignon.carry.core.CarryException
import casa.mignon.carry.core.ErrorCode
import okhttp3.FormBody
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.OkHttpClient
import okhttp3.Request
import org.json.JSONException
import org.json.JSONObject

/** What Login Flow v2 gives at the end: the app password Carry keeps. */
data class NextcloudAccount(val server: String, val loginName: String, val appPassword: String)

/**
 * Nextcloud's Login Flow v2: start it, open [Start.login] in the browser, poll until the person has
 * granted access (the poll answers 404 until then), at most ten minutes.
 */
class NextcloudLogin(
    private val client: OkHttpClient = Http.client(),
    /** Nextcloud names the app password after it ("Carry (Pixel 9)") in the person's security settings */
    private val userAgent: String = "Carry",
    sleep: (Long) -> Unit = { Thread.sleep(it) },
) {
    data class Start(val login: String, val endpoint: String, val token: String)

    private val http = Http(client, StorageKind.NEXTCLOUD, sleep)

    fun start(server: HttpUrl): Start {
        val url = server.newBuilder().addPathSegments("index.php/login/v2").build()
        return http.call({ Request.Builder().url(url).header("User-Agent", userAgent).post(FormBody.Builder().build()).build() }) { r ->
            if (r.code == 404) throw CarryException(ErrorCode.IO, "This isn't a Nextcloud server.")
            if (!r.isSuccessful) http.fail(r)
            try {
                val o = JSONObject(r.body!!.string())
                val poll = o.getJSONObject("poll")
                Start(o.getString("login"), poll.getString("endpoint"), poll.getString("token"))
            } catch (e: JSONException) {
                throw CarryException(ErrorCode.IO, "This isn't a Nextcloud server.", e)
            }
        }
    }

    /** The account once the person granted access, null while they haven't. */
    fun poll(start: Start): NextcloudAccount? {
        val url = start.endpoint.toHttpUrlOrNull() ?: throw CarryException(ErrorCode.IO, Messages.io(StorageKind.NEXTCLOUD))
        return http.call({
            Request.Builder().url(url).header("User-Agent", userAgent).post(FormBody.Builder().add("token", start.token).build()).build()
        }) { r ->
            when {
                r.code == 404 -> null
                r.isSuccessful -> try {
                    val o = JSONObject(r.body!!.string())
                    NextcloudAccount(o.getString("server"), o.getString("loginName"), o.getString("appPassword"))
                } catch (e: JSONException) {
                    throw CarryException(ErrorCode.IO, Messages.io(StorageKind.NEXTCLOUD), e)
                }
                else -> http.fail(r)
            }
        }
    }

    /** Polls every [everyMs] until the account comes, [cancelled] says stop, or [timeoutMs] passed. */
    fun await(
        start: Start,
        clock: () -> Long = System::currentTimeMillis,
        wait: (Long) -> Unit = { Thread.sleep(it) },
        cancelled: () -> Boolean = { false },
        timeoutMs: Long = TIMEOUT_MS,
        everyMs: Long = 2000,
    ): NextcloudAccount {
        val end = clock() + timeoutMs
        while (clock() < end && !cancelled()) {
            try {
                poll(start)?.let { return it }
            } catch (e: CarryException) {
                // A phone switching networks while the person types their password: keep polling
                if (e.code != ErrorCode.OFFLINE) throw e
            }
            wait(everyMs)
        }
        throw CarryException(ErrorCode.CANCELLED, "The sign-in was cancelled.")
    }

    companion object {
        const val TIMEOUT_MS = 10 * 60_000L

        /**
         * The server as typed ("cloud.example.com", "https://example.com/nextcloud/") as a base URL.
         * https only; [allowLocalHttp] (debug builds) lets http://localhost and the emulator's host in.
         */
        fun serverUrl(input: String, allowLocalHttp: Boolean): HttpUrl {
            var s = input.trim()
            if (!s.contains("://")) s = "https://$s"
            s = s.removeSuffix("/index.php").removeSuffix("/index.php/")
            val url = s.toHttpUrlOrNull() ?: throw CarryException(ErrorCode.IO, "This server address isn't right.")
            val local = url.host == "localhost" || url.host == "10.0.2.2" || url.host == "127.0.0.1"
            if (url.scheme != "https" && !(allowLocalHttp && local)) {
                throw CarryException(ErrorCode.IO, "Carry only connects to https servers.")
            }
            val b = url.newBuilder().query(null).fragment(null)
            if (url.pathSegments.lastOrNull() != "") b.addPathSegment("")
            return b.build()
        }
    }
}
