package casa.mignon.carry

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.DocumentsContract
import android.provider.Settings
import androidx.activity.result.ActivityResult
import androidx.activity.result.ActivityResultLauncher
import androidx.activity.result.IntentSenderRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.FileProvider
import casa.mignon.carry.core.CarryException
import casa.mignon.carry.core.ErrorCode
import casa.mignon.carry.core.TreePath
import casa.mignon.carry.storage.NextcloudAccount
import casa.mignon.carry.storage.NextcloudLogin
import casa.mignon.carry.storage.NextcloudStorage
import casa.mignon.carry.storage.Storage
import casa.mignon.carry.storage.StorageKind
import casa.mignon.carry.sync.DriveAuth
import casa.mignon.carry.sync.Engine
import casa.mignon.carry.sync.activity
import casa.mignon.carry.sync.changePassphrase
import casa.mignon.carry.sync.listFiles
import casa.mignon.carry.sync.saveFile
import casa.mignon.carry.sync.setEncryption
import casa.mignon.carry.sync.setSyncOptions
import casa.mignon.carry.sync.unlock
import com.getcapacitor.JSObject
import com.getcapacitor.PermissionState
import com.getcapacitor.Plugin
import com.getcapacitor.PluginCall
import com.getcapacitor.PluginMethod
import com.getcapacitor.annotation.ActivityCallback
import com.getcapacitor.annotation.CapacitorPlugin
import com.getcapacitor.annotation.Permission
import com.getcapacitor.annotation.PermissionCallback
import com.google.android.gms.auth.api.identity.Identity
import com.google.android.gms.common.api.ApiException
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.atomic.AtomicInteger

/**
 * The web side's bridge (web/src/lib/bridge.ts `CarryBridge`, docs/bridge.md). Every method answers
 * one object or rejects with a code and a message for people. Anything slow runs on the engine's
 * threads: Capacitor calls plugins on one thread, and a run must not hold up `status`.
 */
@CapacitorPlugin(
    name = "Carry",
    permissions = [
        Permission(alias = "notifications", strings = [android.Manifest.permission.POST_NOTIFICATIONS]),
        // Android 8 to 10: the old storage permission instead of All files access
        Permission(alias = "storage", strings = [android.Manifest.permission.WRITE_EXTERNAL_STORAGE, android.Manifest.permission.READ_EXTERNAL_STORAGE]),
    ],
)
class CarryPlugin : Plugin() {
    private lateinit var googleLauncher: ActivityResultLauncher<IntentSenderRequest>
    /** The Drive sign-in waiting for Google's page, and what to do once it's done */
    private var googlePending: Pair<PluginCall, (Storage, String) -> JSONObject>? = null
    /** A newer Nextcloud sign-in ends the polling of an older one */
    private val ncGeneration = AtomicInteger()

    private val listener = object : Engine.Listener {
        override fun status(status: JSONObject) = notifyListeners("status", js(status))
        override fun progress(label: String?, done: Int, total: Int, id: String?) {
            // Capacitor can't send null: { done: -1 } stands for it (bridge.md)
            val p = if (label == null) JSObject().put("done", -1) else JSObject().put("label", label).put("done", done).put("total", total)
                .apply { if (id != null) put("id", id) }
            notifyListeners("progress", p)
        }
    }

    override fun load() {
        Engine.init(context)
        Engine.listen(listener)
        googleLauncher = activity.registerForActivityResult(ActivityResultContracts.StartIntentSenderForResult()) { onGoogle(it) }
        instance = this
        pendingOpen?.let { open(it) }
    }

    /** The app opened on a page (a widget's sync, a notification): the UI's router goes there. */
    fun open(path: String) {
        pendingOpen = null
        // Retained: a UI still loading gets it once it listens
        notifyListeners("open", JSObject().put("path", path), true)
    }

    override fun handleOnDestroy() {
        if (instance === this) instance = null
        Engine.unlisten(listener)
        super.handleOnDestroy()
    }

    /** Back from a system screen (All files access, battery): the access may have changed. */
    override fun handleOnResume() {
        super.handleOnResume()
        Engine.executor.execute { Engine.emitStatus() }
    }

    // ---- Helpers ----

    private fun js(o: JSONObject): JSObject = JSObject.fromJSONObject(o)

    private fun PluginCall.fail(e: Throwable) {
        val c = Engine.asCarry(e)
        android.util.Log.w("Carry", "$methodName failed: ${c.code.id}: ${c.message}", e)
        reject(c.message, c.code.id)
    }

    /** Runs [body] off Capacitor's thread and answers with what it returns. */
    private fun async(call: PluginCall, body: () -> JSONObject) {
        Engine.executor.execute {
            try {
                call.resolve(js(body()))
            } catch (e: Throwable) {
                call.fail(e)
            }
        }
    }

    private fun PluginCall.need(name: String): String =
        getString(name)?.takeIf { it.isNotEmpty() } ?: throw CarryException(ErrorCode.IO, "Something is missing in this request.")

    // ---- Status and storage ----

    @PluginMethod
    fun status(call: PluginCall) = async(call) { Engine.status() }

    @PluginMethod
    fun connectDrive(call: PluginCall) = drive(call) { s, email -> Engine.connect(s, email, null) }

    @PluginMethod
    fun connectNextcloud(call: PluginCall) {
        val server = call.getString("server").orEmpty()
        nextcloud(call, server) { s, acc -> Engine.connect(s, s.account(), acc) }
    }

    @PluginMethod
    fun disconnect(call: PluginCall) = async(call) { Engine.disconnect() }

    @PluginMethod
    fun moveStorage(call: PluginCall) {
        when (StorageKind.of(call.getString("to"))) {
            StorageKind.DRIVE -> drive(call) { s, email -> Engine.moveStorage(s, email, null) }
            StorageKind.NEXTCLOUD -> nextcloud(call, call.getString("server").orEmpty()) { s, acc -> Engine.moveStorage(s, s.account(), acc) }
            null -> call.reject("Choose Google Drive or Nextcloud.", ErrorCode.IO.id)
        }
    }

    /** Google's sign-in: silent when already granted, else Google's own page, then [then]. */
    private fun drive(call: PluginCall, then: (Storage, String) -> JSONObject) {
        Engine.executor.execute {
            try {
                val r = DriveAuth.authorize(context)
                val pi = r.pendingIntent
                if (r.hasResolution() && pi != null) {
                    googlePending = call to then
                    activity.runOnUiThread { googleLauncher.launch(IntentSenderRequest.Builder(pi.intentSender).build()) }
                } else {
                    finishDrive(call, then)
                }
            } catch (e: Throwable) {
                call.fail(e)
            }
        }
    }

    private fun onGoogle(result: ActivityResult) {
        val (call, then) = googlePending ?: return
        googlePending = null
        Engine.executor.execute {
            try {
                // A closed page isn't always the person's cancel: Google puts its refusal in the
                // result's data (a wrong client, a blocked account), so read it before calling it one.
                val r = try {
                    Identity.getAuthorizationClient(context).getAuthorizationResultFromIntent(result.data)
                } catch (e: Throwable) {
                    if (result.resultCode != Activity.RESULT_OK && (result.data == null || e !is ApiException)) {
                        android.util.Log.w("Carry", "Google sign-in closed: result ${result.resultCode}", e)
                        throw CarryException(ErrorCode.CANCELLED, "The sign-in was cancelled.")
                    }
                    throw DriveAuth.refused(e)
                }
                if (r.accessToken == null) throw CarryException(ErrorCode.AUTH, "Google Drive refused the sign-in. Connect again.")
                finishDrive(call, then)
            } catch (e: Throwable) {
                call.fail(e)
            }
        }
    }

    private fun finishDrive(call: PluginCall, then: (Storage, String) -> JSONObject) {
        val s = Engine.driveStorage()
        call.resolve(js(then(s, s.account())))
    }

    /** Login Flow v2: Nextcloud's page in the browser, polled until the app password comes. */
    private fun nextcloud(call: PluginCall, server: String, then: (NextcloudStorage, NextcloudAccount) -> JSONObject) {
        val generation = ncGeneration.incrementAndGet()
        Engine.executor.execute {
            try {
                val url = NextcloudLogin.serverUrl(server, BuildConfig.DEBUG)
                val login = NextcloudLogin(userAgent = "Carry (${Engine.local.deviceName})")
                val start = login.start(url)
                activity.runOnUiThread {
                    runCatching { activity.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(start.login))) }
                }
                val acc = login.await(start, cancelled = { ncGeneration.get() != generation })
                val s = NextcloudStorage(acc.server, acc.loginName, acc.appPassword)
                s.mkdirs("")
                call.resolve(js(then(s, acc)))
            } catch (e: Throwable) {
                call.fail(e)
            }
        }
    }

    // ---- Folders and presets ----

    @PluginMethod
    fun detect(call: PluginCall) = async(call) { JSONObject().put("items", JSONArray(Engine.detect().map { it.toJson() })) }

    @PluginMethod
    fun searchPcGames(call: PluginCall) = call.reject("PC games are on Linux only.", ErrorCode.IO.id)

    @PluginMethod
    fun pickFolder(call: PluginCall) {
        startActivityForResult(call, Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), "onFolder")
    }

    @ActivityCallback
    private fun onFolder(call: PluginCall?, result: ActivityResult) {
        call ?: return
        val uri = result.data?.data
        if (result.resultCode != Activity.RESULT_OK || uri == null) return call.resolve(JSObject().put("folder", JSONObject.NULL))
        val path = runCatching { TreePath.of(DocumentsContract.getTreeDocumentId(uri)) }.getOrNull()
            ?: return call.reject("Carry can't use this place. Pick a folder on the phone or the SD card.", ErrorCode.ACCESS.id)
        call.resolve(JSObject().put("folder", path))
    }

    // ---- Syncs ----

    @PluginMethod
    fun addSync(call: PluginCall) = async(call) {
        Engine.addSync(
            call.getString("name").orEmpty(), call.getString("preset").orEmpty(), call.need("folder"),
            call.getString("passphrase")?.takeIf { it.isNotEmpty() },
        )
    }

    @PluginMethod
    fun setSyncOptions(call: PluginCall) = async(call) { Engine.setSyncOptions(call.need("id"), call.data) }

    // PBKDF2 (600000 rounds) runs on the engine's threads like everything slow

    @PluginMethod
    fun setEncryption(call: PluginCall) = async(call) {
        val p = if (call.data.isNull("passphrase")) null else call.getString("passphrase")?.takeIf { it.isNotEmpty() }
        Engine.setEncryption(call.need("id"), p)
    }

    @PluginMethod
    fun changePassphrase(call: PluginCall) = async(call) {
        Engine.changePassphrase(call.need("id"), call.getString("old").orEmpty(), call.getString("passphrase").orEmpty())
    }

    @PluginMethod
    fun unlock(call: PluginCall) = async(call) { Engine.unlock(call.need("id"), call.getString("passphrase").orEmpty()) }

    @PluginMethod
    fun activity(call: PluginCall) = async(call) { JSONObject().put("items", Engine.activity(call.need("id"))) }

    @PluginMethod
    fun listFiles(call: PluginCall) = async(call) {
        JSONObject().put("items", Engine.listFiles(call.need("id"), call.getString("version")?.takeIf { it.isNotEmpty() }))
    }

    @PluginMethod
    fun saveFile(call: PluginCall) = async(call) {
        JSONObject().put("saved", Engine.saveFile(call.need("id"), call.need("path"), call.getString("version")?.takeIf { it.isNotEmpty() }))
    }

    @PluginMethod
    fun setFolder(call: PluginCall) = async(call) { Engine.setFolder(call.need("id"), call.need("folder")) }

    @PluginMethod
    fun renameSync(call: PluginCall) = async(call) { Engine.renameSync(call.need("id"), call.getString("name").orEmpty()) }

    @PluginMethod
    fun removeSync(call: PluginCall) = async(call) {
        Engine.removeSync(call.need("id"), call.getBoolean("everywhere", false) ?: false)
    }

    /** The UI started or came back to the front: a catch-up in the background, answered at once. */
    @PluginMethod
    fun opened(call: PluginCall) {
        call.resolve()
        Engine.executor.execute { Engine.opened() }
    }

    @PluginMethod
    fun pauseSync(call: PluginCall) = async(call) { Engine.pauseSync(call.need("id")) }

    @PluginMethod
    fun syncNow(call: PluginCall) = async(call) { Engine.syncNow(call.getString("id")?.takeIf { it.isNotEmpty() }) }

    @PluginMethod
    fun versions(call: PluginCall) = async(call) { JSONObject().put("versions", Engine.versions(call.need("id"))) }

    @PluginMethod
    fun restore(call: PluginCall) = async(call) { Engine.restore(call.need("id"), call.need("version")) }

    @PluginMethod
    fun setSettings(call: PluginCall) = async(call) { Engine.setSettings(call.data) }

    @PluginMethod
    fun renameDevice(call: PluginCall) = async(call) { Engine.renameDevice(call.getString("name").orEmpty()) }

    // ---- Access ----

    @PluginMethod
    fun requestAccess(call: PluginCall) {
        val pkg = Uri.parse("package:${context.packageName}")
        when (call.getString("kind")) {
            "files" -> if (Build.VERSION.SDK_INT >= 30) {
                val ok = runCatching { startOutside(Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, pkg)) }.isSuccess
                if (!ok) startOutside(Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION))
            } else if (getPermissionState("storage") != PermissionState.GRANTED) {
                return requestPermissionForAlias("storage", call, "onPermission")
            }
            "notifications" -> if (Build.VERSION.SDK_INT >= 33 && getPermissionState("notifications") == PermissionState.PROMPT) {
                return requestPermissionForAlias("notifications", call, "onPermission")
            } else {
                startOutside(Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName))
            }
            "battery" -> {
                // Carry is sideloaded: asking directly is allowed (Play's rule against it doesn't apply)
                @android.annotation.SuppressLint("BatteryLife")
                val i = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, pkg)
                if (runCatching { startOutside(i) }.isFailure) startOutside(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
            }
            "usage" -> {
                val ok = runCatching { startOutside(Intent(Settings.ACTION_USAGE_ACCESS_SETTINGS, pkg)) }.isSuccess
                if (!ok) startOutside(Intent(Settings.ACTION_USAGE_ACCESS_SETTINGS))
            }
            else -> return call.reject("Unknown access.", ErrorCode.IO.id)
        }
        call.resolve()
    }

    @PermissionCallback
    private fun onPermission(call: PluginCall) {
        call.resolve()
        Engine.executor.execute { Engine.emitStatus() }
    }

    // ---- Links and updates (as Shield) ----

    @PluginMethod
    fun openUrl(call: PluginCall) {
        val url = call.getString("url") ?: return call.reject("No link.", ErrorCode.IO.id)
        if (!url.startsWith("https://")) return call.reject("Only https links open here.", ErrorCode.IO.id)
        startOutside(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
        call.resolve()
    }

    /** Downloads the release's APK into the cache and opens Android's installer. Only https from GitHub. */
    @PluginMethod
    fun installUpdate(call: PluginCall) {
        val url = call.getString("url") ?: return call.reject("No file.", ErrorCode.IO.id)
        if (!github(url)) return call.reject("Updates only come from GitHub.", ErrorCode.IO.id)
        // No canRequestPackageInstalls() check first: Android's installer asks itself (Shield's lesson)
        Engine.executor.execute {
            try {
                val dir = File(context.cacheDir, "updates").apply { mkdirs() }
                val file = File(dir, "carry.apk")
                fun open(u: String) = (URL(u).openConnection() as HttpURLConnection).apply {
                    instanceFollowRedirects = false
                    connectTimeout = 15_000
                    readTimeout = 30_000
                }
                var conn = open(url)
                // GitHub sends release files through a redirect to its file host: each hop is checked
                var hops = 0
                while (conn.responseCode in 300..399 && hops < 5) {
                    val next = conn.getHeaderField("Location") ?: break
                    if (!github(next)) throw IllegalStateException("redirect")
                    conn.disconnect()
                    conn = open(next)
                    hops++
                }
                if (conn.responseCode != 200) throw IllegalStateException("HTTP ${conn.responseCode}")
                conn.inputStream.use { input -> file.outputStream().use { input.copyTo(it) } }
                val uri = FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", file)
                val install = Intent(Intent.ACTION_VIEW)
                    .setDataAndType(uri, "application/vnd.android.package-archive")
                    .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
                activity.runOnUiThread { context.startActivity(install) }
                call.resolve()
            } catch (e: Exception) {
                call.reject("The update could not be downloaded.", ErrorCode.OFFLINE.id)
            }
        }
    }

    private fun github(url: String): Boolean {
        val host = runCatching { URL(url).host }.getOrNull().orEmpty()
        return url.startsWith("https://") && (host == "github.com" || host.endsWith(".githubusercontent.com"))
    }

    private fun startOutside(intent: Intent) {
        context.startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }

    companion object {
        @Volatile var instance: CarryPlugin? = null
        /** A page asked for before the plugin loaded */
        @Volatile var pendingOpen: String? = null
    }
}
