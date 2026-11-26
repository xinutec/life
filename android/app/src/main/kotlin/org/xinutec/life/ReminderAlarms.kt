package org.xinutec.life

import android.app.AlarmManager
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.os.Build
import org.json.JSONObject
import java.time.Instant
import java.time.ZoneId

/** A reminder as the web app asked for it. */
data class Reminder(
    val id: String,
    val whenMs: Long,
    val title: String,
    val body: String,
    val url: String?,
)

/**
 * The first firing after [nowMs] of a reminder due at [whenMs] that repeats
 * daily, at the same wall-clock time in [zone] (so a DST change keeps 09:00).
 */
fun nextDaily(whenMs: Long, nowMs: Long, zone: ZoneId): Long {
    var at = Instant.ofEpochMilli(whenMs).atZone(zone)
    while (at.toInstant().toEpochMilli() <= nowMs) at = at.plusDays(1)
    return at.toInstant().toEpochMilli()
}

/**
 * Alarms for reminders, and the list of them kept on the phone.
 *
 * ⚠ Android drops every alarm on a reboot and on an app update, and the web app
 * only re-arms when it is opened, which is exactly when a reminder is not
 * needed. The stored list is what [ReminderRestoreReceiver] re-arms from.
 */
object ReminderAlarms {
    private const val PREFS = "reminders"

    fun schedule(context: Context, reminder: Reminder) {
        prefs(context).edit().putString(reminder.id, encode(reminder)).apply()
        arm(context, reminder)
    }

    /** Cancel a pending reminder and dismiss any notification it already posted. */
    fun cancel(context: Context, id: String) {
        prefs(context).edit().remove(id).apply()
        val intent = Intent(context, ReminderReceiver::class.java)
        context.getSystemService(AlarmManager::class.java).cancel(broadcastFor(context, id, intent))
        context.getSystemService(NotificationManager::class.java).cancel(id.hashCode())
    }

    fun stored(context: Context): List<Reminder> =
        prefs(context).all.values.mapNotNull { (it as? String)?.let(::decode) }

    private fun arm(context: Context, r: Reminder) {
        val intent =
            Intent(context, ReminderReceiver::class.java).apply {
                putExtra(ReminderReceiver.EXTRA_ID, r.id)
                putExtra(ReminderReceiver.EXTRA_WHEN, r.whenMs)
                putExtra(ReminderReceiver.EXTRA_TITLE, r.title)
                putExtra(ReminderReceiver.EXTRA_BODY, r.body)
                if (r.url != null) putExtra(ReminderReceiver.EXTRA_URL, r.url)
            }
        val am = context.getSystemService(AlarmManager::class.java)
        // Exact where allowed (USE_EXACT_ALARM is auto-granted for this sideloaded
        // app); inexact if a future policy revokes it: late, never lost.
        val pending = broadcastFor(context, r.id, intent)
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S || am.canScheduleExactAlarms()) {
            am.setExactAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, r.whenMs, pending)
        } else {
            am.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, r.whenMs, pending)
        }
    }

    /** Keyed by the reminder id, so a re-schedule replaces and a cancel matches
     *  (extras don't affect the match). */
    private fun broadcastFor(context: Context, id: String, intent: Intent): PendingIntent =
        PendingIntent.getBroadcast(
            context,
            id.hashCode(),
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

    private fun prefs(context: Context) = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    private fun encode(r: Reminder): String =
        JSONObject()
            .put("id", r.id)
            .put("whenMs", r.whenMs)
            .put("title", r.title)
            .put("body", r.body)
            .put("url", r.url ?: JSONObject.NULL)
            .toString()

    private fun decode(s: String): Reminder? =
        runCatching {
            val o = JSONObject(s)
            Reminder(
                id = o.getString("id"),
                whenMs = o.getLong("whenMs"),
                title = o.getString("title"),
                body = o.getString("body"),
                url = if (o.isNull("url")) null else o.getString("url"),
            )
        }.getOrNull()
}
