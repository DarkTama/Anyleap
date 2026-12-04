package dev.anyleap.companion.platform

import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import android.util.Log
import dev.anyleap.companion.CompanionApp
import dev.anyleap.companion.data.isAdbNotice

private const val TAG = "AnyLeapNotif"

/** Logs notification lifecycle and delivery timestamps (ids/times only, never content). */
class CompanionNotificationListener : NotificationListenerService() {
    override fun onListenerConnected() {
        val active = activeNotifications
        Log.i(TAG, "connected active=${active?.size ?: -1}")
        // A debugging notice that was already up counts too.
        notice.value = active?.any(::isDebugNotice) == true
    }

    override fun onListenerDisconnected() {
        Log.i(TAG, "disconnected")
        notice.value = false
    }

    override fun onNotificationPosted(sbn: StatusBarNotification?) {
        if (sbn == null) return
        if (isDebugNotice(sbn)) notice.value = true
        val now = System.currentTimeMillis()
        Log.i(TAG, "posted id=${sbn.id} postTime=${sbn.postTime} now=$now delayMs=${now - sbn.postTime}")
    }

    override fun onNotificationRemoved(sbn: StatusBarNotification?) {
        if (sbn == null) return
        if (isDebugNotice(sbn)) notice.value = false
        Log.i(TAG, "removed id=${sbn.id} now=${System.currentTimeMillis()}")
    }

    private val notice get() = (application as CompanionApp).adbNotice

    // Package, channel and id only: a notification's text is never read.
    private fun isDebugNotice(sbn: StatusBarNotification) =
        isAdbNotice(sbn.packageName, sbn.notification.channelId, sbn.id)
}
