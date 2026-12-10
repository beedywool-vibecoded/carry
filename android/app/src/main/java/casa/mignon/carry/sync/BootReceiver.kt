package casa.mignon.carry.sync

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/** After a reboot or an update the watcher must be started again (WorkManager keeps its own jobs). */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action == Intent.ACTION_BOOT_COMPLETED || intent.action == Intent.ACTION_MY_PACKAGE_REPLACED) {
            runCatching { Triggers.apply(context) }
        }
    }
}
