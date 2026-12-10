package dev.anyleap.companion.platform

import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import android.util.Log
import dev.anyleap.companion.CompanionApp
import dev.anyleap.companion.data.isAdbNotice
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import uniffi.anyleap_proto.NotifWire
import uniffi.anyleap_proto.notifFromInput

private const val TAG = "AnyLeapNotif"

/** Watches the active notifications for the paired PCs. Logs ids, times and counts, never content. */
class CompanionNotificationListener : NotificationListenerService() {
    override fun onListenerConnected() {
        instance = this
        val active = activeNotifications
        Log.i(TAG, "connected active=${active?.size ?: -1}")
        // A debugging notice that was already up counts too.
        notice.value = active?.any(::isDebugNotice) == true
        changed()
    }

    override fun onListenerDisconnected() {
        Log.i(TAG, "disconnected")
        instance = null
        notice.value = false
        changed()
    }

    override fun onNotificationPosted(sbn: StatusBarNotification?) {
        if (sbn == null) return
        if (isDebugNotice(sbn)) notice.value = true
        val now = System.currentTimeMillis()
        Log.i(TAG, "posted id=${sbn.id} postTime=${sbn.postTime} now=$now delayMs=${now - sbn.postTime}")
        changed()
    }

    override fun onNotificationRemoved(sbn: StatusBarNotification?) {
        if (sbn == null) return
        if (isDebugNotice(sbn)) notice.value = false
        Log.i(TAG, "removed id=${sbn.id} now=${System.currentTimeMillis()}")
        changed()
    }

    private val notice get() = (application as CompanionApp).adbNotice

    // Package, channel and id only.
    private fun isDebugNotice(sbn: StatusBarNotification) =
        isAdbNotice(sbn.packageName, sbn.notification.channelId, sbn.id)

    private val labels by lazy {
        LabelCache { name ->
            runCatching {
                packageManager.getApplicationLabel(packageManager.getApplicationInfo(name, 0)).toString()
            }.getOrNull()
        }
    }

    /** Everything but this app's own notifications, or null if the system did not hand them out. */
    private fun forwardable(): List<NotifWire>? {
        val active = runCatching { activeNotifications }.getOrNull() ?: return null
        return active.filter { it.packageName != packageName }.mapNotNull {
            // Another app's extras can fail to unpack: that one is left out.
            runCatching { notifFromInput(readNotification(it, labels)) }.getOrNull()
        }
    }

    companion object {
        /** The bound listener, if any. */
        @Volatile var instance: CompanionNotificationListener? = null
            private set

        private val mutableChanges = MutableStateFlow(0)

        /** Counts up on every change; a slow reader sees only the latest. Zero until the first one. */
        val changes: StateFlow<Int> = mutableChanges

        private fun changed() = mutableChanges.update { it + 1 }

        /** The set the PCs should now have, or null to leave it as it is. Not for the main thread. */
        fun snapshot(): List<NotifWire>? {
            val listener = instance ?: return emptyList()
            return listener.forwardable()?.also { Log.i(TAG, "snapshot count=${it.size}") }
        }
    }
}
