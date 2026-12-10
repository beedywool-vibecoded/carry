package casa.mignon.carry.sync

import android.content.Context
import androidx.work.Worker
import androidx.work.WorkerParameters

/** The `schedule` run; WorkManager already waited for the right network. */
class SyncWorker(context: Context, params: WorkerParameters) : Worker(context, params) {
    override fun doWork(): Result {
        Engine.init(applicationContext)
        Engine.runBackground(checkNetwork = false)
        // Never `retry`: a failure is told once, and the next period tries again anyway
        return Result.success()
    }
}
