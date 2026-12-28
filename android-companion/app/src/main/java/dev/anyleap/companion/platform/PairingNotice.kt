package dev.anyleap.companion.platform

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.RemoteInput
import dev.anyleap.companion.BuildConfig
import dev.anyleap.companion.CompanionApp
import dev.anyleap.companion.R
import dev.anyleap.companion.data.HelperState
import dev.anyleap.companion.data.Reason
import dev.anyleap.companion.data.helperText
import kotlin.concurrent.thread

private const val CHANNEL = "helper-code"
private const val NOTICE_ID = 8
private const val EXTRA_CODE = "code"
/** A receiver has about ten seconds. */
private const val HOLD_MS = 9_000L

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

    fun cancel() = manager.cancel(NOTICE_ID)

    fun show(state: HelperState) {
        if (state == HelperState.Off || state == HelperState.Unsupported) return cancel()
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
            state is HelperState.Failed && state.reason != Reason.NotTurnedOff
        if (waits) notice.addAction(codeAction())
        try {
            NotificationManagerCompat.from(context).notify(NOTICE_ID, notice.build())
        } catch (e: SecurityException) {
            // Notifications were turned off: the page says the state.
        }
    }

    private fun codeAction(): NotificationCompat.Action {
        // Mutable for this one use, the reply: the intent names its receiver, which is not exported.
        val reply = PendingIntent.getBroadcast(
            context,
            0,
            Intent(context, HelperCodeReceiver::class.java),
            PendingIntent.FLAG_MUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        return NotificationCompat.Action.Builder(0, "Type the code", reply)
            .addRemoteInput(RemoteInput.Builder(EXTRA_CODE).setLabel("6 digits").build())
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

class HelperCodeReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (!BuildConfig.HELPER) return
        val code = RemoteInput.getResultsFromIntent(intent)?.getCharSequence(EXTRA_CODE)?.toString() ?: return
        val app = context.applicationContext as CompanionApp
        val pending = goAsync()
        val work = thread { app.helper.code(code) }
        // ponytail: a slow pairing runs on after the hold, in a process Android may then freeze; a
        // foreground service holds it, if that is seen on a phone.
        thread {
            work.join(HOLD_MS)
            pending.finish()
        }
    }
}
