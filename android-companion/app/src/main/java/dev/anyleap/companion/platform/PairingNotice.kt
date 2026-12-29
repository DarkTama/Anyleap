package dev.anyleap.companion.platform

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.RemoteInput
import dev.anyleap.companion.R
import dev.anyleap.companion.data.HelperState
import dev.anyleap.companion.data.Reason
import dev.anyleap.companion.data.helperText
import dev.anyleap.companion.data.showsNotice

private const val CHANNEL = "helper-code"
const val HELPER_NOTICE_ID = 8
const val EXTRA_HELPER_CODE = "code"

/**
 * The set-up of the phone helper in one notification, with the field for the pairing code: leaving
 * Android's dialog ends the code, so it cannot be typed on a page of the app. Not on the lock screen.
 */
class PairingNotice(private val context: Context) {
    private val manager = context.getSystemService(NotificationManager::class.java)

    fun canShow(): Boolean {
        channel()
        return NotificationManagerCompat.from(context).areNotificationsEnabled() &&
            manager.getNotificationChannel(CHANNEL)?.importance != NotificationManager.IMPORTANCE_NONE
    }

    fun cancel() = manager.cancel(HELPER_NOTICE_ID)

    fun show(state: HelperState) {
        if (!showsNotice(state)) return cancel()
        try {
            NotificationManagerCompat.from(context).notify(HELPER_NOTICE_ID, build(state))
        } catch (e: SecurityException) {
            // Notifications were turned off: the page says the state.
        }
    }

    fun build(state: HelperState): Notification {
        channel()
        val text = helperText(state)
        val notice = NotificationCompat.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_pc)
            .setContentTitle("Control from a PC")
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setVisibility(NotificationCompat.VISIBILITY_SECRET)
            .setOnlyAlertOnce(true)
        val waits = state == HelperState.WaitingForCode ||
            state is HelperState.Failed && state.reason != Reason.NotTurnedOff && state.reason != Reason.NotTurnedOffStillOn
        if (waits) notice.addAction(codeAction())
        return notice.build()
    }

    private fun codeAction(): NotificationCompat.Action {
        // Mutable for this one use, the reply: the intent names its service, which is not exported.
        val reply = PendingIntent.getForegroundService(
            context,
            0,
            Intent(context, HelperSetupService::class.java),
            PendingIntent.FLAG_MUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        return NotificationCompat.Action.Builder(0, "Type the code", reply)
            .addRemoteInput(RemoteInput.Builder(EXTRA_HELPER_CODE).setLabel("6 digits").build())
            .setAllowGeneratedReplies(false)
            .build()
    }

    private fun channel() {
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL, "Set-up of control from a PC", NotificationManager.IMPORTANCE_HIGH)
                .apply { lockscreenVisibility = Notification.VISIBILITY_SECRET },
        )
    }
}
