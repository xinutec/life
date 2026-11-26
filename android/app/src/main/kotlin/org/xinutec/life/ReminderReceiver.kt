package org.xinutec.life

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import androidx.core.app.NotificationCompat
import java.time.ZoneId

/**
 * Posts a reminder when its alarm fires ([ReminderAlarms.schedule]), then arms
 * the same reminder for the same time tomorrow: the web app refines the time when
 * it is next opened, and until then the nudge repeats daily rather than going
 * quiet after one. Manifest-declared, so it runs with the app closed. A tap
 * opens the reminder's URL; the web app owns timing and text.
 */
class ReminderReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val id = intent.getStringExtra(EXTRA_ID) ?: return
        val reminder =
            Reminder(
                id = id,
                whenMs = intent.getLongExtra(EXTRA_WHEN, System.currentTimeMillis()),
                title = intent.getStringExtra(EXTRA_TITLE) ?: context.getString(R.string.app_name),
                body = intent.getStringExtra(EXTRA_BODY).orEmpty(),
                url = intent.getStringExtra(EXTRA_URL),
            )
        post(context, reminder)
        val next = nextDaily(reminder.whenMs, System.currentTimeMillis(), ZoneId.systemDefault())
        ReminderAlarms.schedule(context, reminder.copy(whenMs = next))
    }

    companion object {
        const val CHANNEL_ID = "reminders"
        const val EXTRA_ID = "reminder_id"
        const val EXTRA_WHEN = "reminder_when"
        const val EXTRA_TITLE = "reminder_title"
        const val EXTRA_BODY = "reminder_body"
        const val EXTRA_URL = "reminder_url"

        /** Show [r] now. Tapping it opens the app at its URL. */
        fun post(context: Context, r: Reminder) {
            ensureChannel(context)
            // SINGLE_TOP so an already-running app is reused (onNewIntent) rather
            // than stacking a second Activity; NEW_TASK because we launch from a
            // receiver.
            val tap =
                Intent(context, MainActivity::class.java).apply {
                    flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP
                    if (r.url != null) putExtra(MainActivity.EXTRA_OPEN_URL, r.url)
                }
            val contentIntent =
                PendingIntent.getActivity(
                    context,
                    r.id.hashCode(),
                    tap,
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
                )
            val notification =
                NotificationCompat
                    .Builder(context, CHANNEL_ID)
                    .setSmallIcon(R.mipmap.ic_launcher)
                    .setContentTitle(r.title)
                    .setContentText(r.body)
                    .setStyle(NotificationCompat.BigTextStyle().bigText(r.body))
                    .setContentIntent(contentIntent)
                    .setAutoCancel(true)
                    .setPriority(NotificationCompat.PRIORITY_DEFAULT)
                    .build()
            // POST_NOTIFICATIONS (Android 13+) may be denied; notify() is then a
            // silent no-op, which is the right degradation from a receiver.
            context
                .getSystemService(NotificationManager::class.java)
                .notify(r.id.hashCode(), notification)
        }

        /** Create the reminders notification channel once; a no-op if it exists. */
        fun ensureChannel(context: Context) {
            val mgr = context.getSystemService(NotificationManager::class.java)
            if (mgr.getNotificationChannel(CHANNEL_ID) != null) return
            mgr.createNotificationChannel(
                NotificationChannel(
                    CHANNEL_ID,
                    "Reminders",
                    NotificationManager.IMPORTANCE_DEFAULT,
                ).apply {
                    description = "Scheduled nudges you set up in the app."
                },
            )
        }
    }
}
