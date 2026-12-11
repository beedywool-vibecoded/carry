package casa.mignon.carry.sync

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import casa.mignon.carry.MainActivity
import casa.mignon.carry.R

/**
 * Carry stays quiet: the watcher's silent notification (Android requires one) and one notification
 * when a background run failed, replaced by the next failure, gone after a run that works.
 */
object Notifier {
    private const val WATCH = "watch"
    private const val PROBLEMS = "problems"
    private const val NEW = "new"
    private const val CONFLICTS = "conflicts"
    const val WATCH_ID = 1
    private const val FAILED_ID = 2

    private fun channels(context: Context) {
        val nm = context.getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(
            NotificationChannel(WATCH, context.getString(R.string.channel_watch), NotificationManager.IMPORTANCE_MIN).apply {
                setShowBadge(false)
                setSound(null, null)
            },
        )
        nm.createNotificationChannel(
            NotificationChannel(PROBLEMS, context.getString(R.string.channel_problems), NotificationManager.IMPORTANCE_LOW),
        )
        nm.createNotificationChannel(NotificationChannel(NEW, context.getString(R.string.channel_new), NotificationManager.IMPORTANCE_LOW))
        nm.createNotificationChannel(
            NotificationChannel(CONFLICTS, context.getString(R.string.channel_conflicts), NotificationManager.IMPORTANCE_LOW),
        )
    }

    /** Opens the app on the sync's page (web route /sync/<id>). */
    private fun openSync(context: Context, id: String): PendingIntent = PendingIntent.getActivity(
        context, id.hashCode(),
        Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
            .putExtra(MainActivity.OPEN, "/sync/$id"),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )

    private fun post(context: Context, channel: String, tag: String, title: String?, text: String, open: PendingIntent) {
        if (!Engine.notificationsAccess()) return
        channels(context)
        val b = Notification.Builder(context, channel)
            .setSmallIcon(R.drawable.ic_carry_glyph)
            .setContentText(text)
            .setStyle(Notification.BigTextStyle().bigText(text))
            .setContentIntent(open)
            .setAutoCancel(true)
            .setOnlyAlertOnce(true)
        if (title != null) b.setContentTitle(title)
        // One per sync and kind: a newer run's replaces the last
        context.getSystemService(NotificationManager::class.java).notify(tag, 0, b.build())
    }

    /** "Notify new files" (docs/options.md §4): background runs only. */
    fun newFiles(context: Context, id: String, text: String) =
        post(context, NEW, "new.$id", null, text, openSync(context, id))

    /** A background run kept this device's copy as a conflict version (as Linux does). */
    fun conflict(context: Context, id: String, name: String) =
        post(context, CONFLICTS, "conflict.$id", "Carry kept both copies", "$name: the newer copy is in the folder. The other is in its versions.", openSync(context, id))

    private fun openApp(context: Context): PendingIntent = PendingIntent.getActivity(
        context, 0,
        Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )

    fun watching(context: Context): Notification {
        channels(context)
        return Notification.Builder(context, WATCH)
            .setSmallIcon(R.drawable.ic_carry_glyph)
            .setContentTitle(context.getString(R.string.watching))
            .setContentIntent(openApp(context))
            .setOngoing(true)
            .setShowWhen(false)
            .build()
    }

    fun failed(context: Context, message: String) {
        if (!Engine.notificationsAccess()) return
        channels(context)
        val n = Notification.Builder(context, PROBLEMS)
            .setSmallIcon(R.drawable.ic_carry_glyph)
            .setContentTitle(context.getString(R.string.sync_failed))
            .setContentText(message)
            .setStyle(Notification.BigTextStyle().bigText(message))
            .setContentIntent(openApp(context))
            .setAutoCancel(true)
            .setOnlyAlertOnce(true)
            .build()
        context.getSystemService(NotificationManager::class.java).notify(FAILED_ID, n)
    }

    fun clear(context: Context) {
        context.getSystemService(NotificationManager::class.java).cancel(FAILED_ID)
    }
}
