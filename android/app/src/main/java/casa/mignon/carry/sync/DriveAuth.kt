package casa.mignon.carry.sync

import android.content.Context
import casa.mignon.carry.core.CarryException
import casa.mignon.carry.core.ErrorCode
import casa.mignon.carry.storage.Messages
import casa.mignon.carry.storage.StorageKind
import com.google.android.gms.auth.api.identity.AuthorizationRequest
import com.google.android.gms.auth.api.identity.AuthorizationResult
import com.google.android.gms.auth.api.identity.Identity
import com.google.android.gms.common.api.Scope
import com.google.android.gms.tasks.Tasks
import java.util.concurrent.ExecutionException
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException

/**
 * Google's sign-in for Drive through Play services' AuthorizationClient (no client id in the app: the
 * Android OAuth client is matched by package name and signing key). Once granted, authorize()
 * answers silently with a fresh access token, which is how background runs get one; when it would
 * need the person, a background run fails with `auth`.
 */
object DriveAuth {
    const val DRIVE_FILE = "https://www.googleapis.com/auth/drive.file"

    val request: AuthorizationRequest = AuthorizationRequest.builder()
        .setRequestedScopes(listOf(Scope(DRIVE_FILE), Scope("email"), Scope("openid")))
        .build()

    /** Asks Play services; the result may need the person ([AuthorizationResult.hasResolution]). */
    fun authorize(context: Context): AuthorizationResult = try {
        Tasks.await(Identity.getAuthorizationClient(context).authorize(request), 60, TimeUnit.SECONDS)
    } catch (e: ExecutionException) {
        throw CarryException(ErrorCode.AUTH, Messages.auth(StorageKind.DRIVE), e)
    } catch (e: TimeoutException) {
        throw CarryException(ErrorCode.OFFLINE, Messages.offline(StorageKind.DRIVE), e)
    }

    @Volatile private var last: String? = null

    /** A token without showing anything; [fresh] drops the one Drive just refused first. */
    fun token(context: Context, fresh: Boolean): String {
        if (fresh) last?.let { t -> runCatching { clear(context, t) } }
        val r = authorize(context)
        if (r.hasResolution()) throw CarryException(ErrorCode.AUTH, Messages.auth(StorageKind.DRIVE))
        return (r.accessToken ?: throw CarryException(ErrorCode.AUTH, Messages.auth(StorageKind.DRIVE))).also { last = it }
    }

    private fun clear(context: Context, token: String) {
        val req = com.google.android.gms.auth.api.identity.ClearTokenRequest.builder().setToken(token).build()
        Tasks.await(Identity.getAuthorizationClient(context).clearToken(req), 20, TimeUnit.SECONDS)
    }
}
