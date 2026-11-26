package org.xinutec.life

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import java.time.ZoneId

/**
 * Re-arms the stored reminders after a reboot or an update of this app, both of
 * which drop every alarm. A reminder whose time passed while the phone was off is
 * shown now, then moves on to its next daily time.
 */
class ReminderRestoreReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action !in RESTORE_ACTIONS) return
        val now = System.currentTimeMillis()
        for (r in ReminderAlarms.stored(context)) {
            if (r.whenMs <= now) ReminderReceiver.post(context, r)
            val next = nextDaily(r.whenMs, now, ZoneId.systemDefault())
            ReminderAlarms.schedule(context, r.copy(whenMs = next))
        }
    }

    private companion object {
        val RESTORE_ACTIONS = setOf(Intent.ACTION_BOOT_COMPLETED, Intent.ACTION_MY_PACKAGE_REPLACED)
    }
}
