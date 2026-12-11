package casa.mignon.carry.sync

import android.content.Context
import androidx.work.Constraints
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.NetworkType
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import java.util.concurrent.TimeUnit

/**
 * Starts what the person's `when` needs and stops the rest (docs/sync.md, "When a device syncs"):
 * `change` the watcher, `schedule` a WorkManager job, `manual` nothing. Called at boot and after
 * any change to the settings, the storage or the folders.
 */
object Triggers {
    private const val WORK = "carry.schedule"

    fun apply(context: Context) {
        Engine.init(context)
        val local = Engine.local
        val active = local.storageKind != null && local.library?.moved == null &&
            local.syncs().values.any { it.folder != null }
        val s = local.settings
        val wm = WorkManager.getInstance(context)
        if (active && s.whenMode == "change") WatchService.start(context) else WatchService.stop(context)
        if (active && s.whenMode == "schedule") {
            val constraints = Constraints.Builder()
                .setRequiredNetworkType(if (s.wifiOnly) NetworkType.UNMETERED else NetworkType.CONNECTED)
                .setRequiresCharging(s.chargingOnly)
                .build()
            val req = PeriodicWorkRequestBuilder<SyncWorker>(s.every.coerceAtLeast(15).toLong(), TimeUnit.MINUTES)
                .setConstraints(constraints)
                .build()
            wm.enqueueUniquePeriodicWork(WORK, ExistingPeriodicWorkPolicy.UPDATE, req)
        } else {
            wm.cancelUniqueWork(WORK)
        }
        Surfaces.changed()
    }
}
