package dev.anyleap.companion.debug

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import dev.anyleap.companion.CompanionApp
import dev.anyleap.companion.R
import dev.anyleap.companion.data.helperText
import kotlin.concurrent.thread

private const val CHANNEL = "debug-helper"
private const val NOTICE_ID = 900
private const val BEGIN = "begin"
private const val TURN_OFF = "turn-off"
private const val STATE = "state"

/** Posts the debug buttons when the process starts; a provider only for that moment. */
class DebugHelperNotice : ContentProvider() {
    override fun onCreate(): Boolean {
        val context = context ?: return false
        context.getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL, "Helper (debug build)", NotificationManager.IMPORTANCE_LOW),
        )
        fun button(action: String) = PendingIntent.getBroadcast(
            context,
            0,
            Intent(context, DebugHelperReceiver::class.java).setAction(action),
            PendingIntent.FLAG_IMMUTABLE,
        )
        val notice = NotificationCompat.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_pc)
            .setContentTitle("Helper (debug build)")
            .addAction(0, "Set up", button(BEGIN))
            .addAction(0, "Turn off", button(TURN_OFF))
            .addAction(0, "State", button(STATE))
            .build()
        // Refused without the notification permission: allow it and open the app again.
        runCatching { NotificationManagerCompat.from(context).notify(NOTICE_ID, notice) }
        return true
    }

    override fun query(uri: Uri, projection: Array<String>?, selection: String?, args: Array<String>?, order: String?) = null
    override fun getType(uri: Uri): String? = null
    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun delete(uri: Uri, selection: String?, args: Array<String>?) = 0
    override fun update(uri: Uri, values: ContentValues?, selection: String?, args: Array<String>?) = 0
}

class DebugHelperReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val helper = (context.applicationContext as CompanionApp).helper
        val setup = helper.setup
        val pending = goAsync()
        thread {
            try {
                when (intent.action) {
                    BEGIN -> helper.begin()
                    TURN_OFF -> setup.turnOff()
                    STATE -> setup.check()
                }
                Log.i("AnyLeapHelper", "debug: ${helperText(setup.state.value)}")
            } finally {
                pending.finish()
            }
        }
    }
}
