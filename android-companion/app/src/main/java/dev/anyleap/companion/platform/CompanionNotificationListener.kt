package dev.anyleap.companion.platform

import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import android.util.Log

private const val TAG = "AnyLeapNotif"

/** Logs notification lifecycle and delivery timestamps (ids/times only, never content). */
class CompanionNotificationListener : NotificationListenerService() {
    override fun onListenerConnected() {
        Log.i(TAG, "connected active=${activeNotifications?.size ?: -1}")
    }

    override fun onListenerDisconnected() {
        Log.i(TAG, "disconnected")
    }

    override fun onNotificationPosted(sbn: StatusBarNotification?) {
        if (sbn == null) return
        val now = System.currentTimeMillis()
        Log.i(TAG, "posted id=${sbn.id} postTime=${sbn.postTime} now=$now delayMs=${now - sbn.postTime}")
    }

    override fun onNotificationRemoved(sbn: StatusBarNotification?) {
        if (sbn == null) return
        Log.i(TAG, "removed id=${sbn.id} now=${System.currentTimeMillis()}")
    }
}
