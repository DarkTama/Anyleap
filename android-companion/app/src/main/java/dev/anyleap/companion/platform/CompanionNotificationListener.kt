package dev.anyleap.companion.platform

import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import android.util.Log
import dev.anyleap.companion.CompanionApp
import dev.anyleap.companion.data.isAdbNotice
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import uniffi.anyleap_proto.MoneyNoticeWire
import uniffi.anyleap_proto.NotifWire
import uniffi.anyleap_proto.notifFromInput

private const val TAG = "AnyLeapNotif"

/**
 * What to send to the PCs, or null for nothing. A PC takes any set, even an empty one, as "this
 * phone's notifications": before the listener has connected in this process there is no such
 * set. Once it has, losing it, or not knowing the user's choices, means the empty set.
 */
fun notificationsToSend(
    everConnected: Boolean,
    bound: Boolean,
    choicesReadable: Boolean,
    read: () -> List<NotifWire>?,
): List<NotifWire>? = when {
    !everConnected -> null
    !bound || !choicesReadable -> emptyList()
    else -> read()
}

/** What to send ([items], null for nothing), and every app that has a notification up (name and label, if visible). */
class Snapshot(val items: List<NotifWire>?, val seen: Map<String, String?>)

private class Read(val items: List<NotifWire>, val seen: Map<String, String?>)

/** Watches the active notifications for the paired PCs. Logs ids, times and counts, never content. */
class CompanionNotificationListener : NotificationListenerService() {
    override fun onListenerConnected() {
        everConnected = true
        instance = this
        val active = activeNotifications
        Log.i(TAG, "connected active=${active?.size ?: -1}")
        // A debugging notice that was already up counts too.
        notice.value = active?.any(::isDebugNotice) == true
        changed()
        reportDnd()
        // The ones that came while the listener was not bound are still up.
        money.rescan()
    }

    override fun onListenerDisconnected() {
        Log.i(TAG, "disconnected")
        instance = null
        notice.value = false
        changed()
        reportDnd()
    }

    override fun onInterruptionFilterChanged(interruptionFilter: Int) {
        Log.i(TAG, "filter changed")
        reportDnd()
    }

    private fun reportDnd() = (application as CompanionApp).link.reportDnd()

    override fun onNotificationPosted(sbn: StatusBarNotification?) {
        if (sbn == null) return
        if (isDebugNotice(sbn)) notice.value = true
        val now = System.currentTimeMillis()
        Log.i(TAG, "posted id=${sbn.id} postTime=${sbn.postTime} now=$now delayMs=${now - sbn.postTime}")
        changed()
        captureMoney(sbn)
    }

    private val money get() = (application as CompanionApp).money

    /**
     * Before the forwarding filter: an app turned off for the PCs is still a Money source. An app
     * without a source is not read at all.
     */
    private fun captureMoney(sbn: StatusBarNotification) {
        if (sbn.packageName == packageName || !money.wants(sbn.packageName)) return
        runCatching { readMoneyNotice(sbn, ::appLabel) }.getOrNull()?.let { money.capture(listOf(it)) }
    }

    private fun appLabel(name: String): String? = runCatching {
        packageManager.getApplicationLabel(packageManager.getApplicationInfo(name, 0)).toString()
    }.getOrNull()

    /** The active notifications of the Money sources, read for the Money queue. */
    private fun moneyRead(sources: Set<String>): List<MoneyNoticeWire> {
        val active = runCatching { activeNotifications }.getOrNull() ?: return emptyList()
        return moneyNotices(active.toList(), { it.packageName }, { it in sources && it != packageName }) {
            runCatching { readMoneyNotice(it, ::appLabel) }.getOrNull()
        }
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

    /** Null if the system did not hand the notifications out. */
    private fun read(isForwarded: (String) -> Boolean): Read? {
        val active = runCatching { activeNotifications }.getOrNull() ?: return null
        val others = active.filter { it.packageName != packageName }
        val items = others.filter { isForwarded(it.packageName) }.mapNotNull {
            // Another app's extras can fail to unpack: that one is left out.
            runCatching { notifFromInput(readNotification(it, labels)) }.getOrNull()
        }
        return Read(items, others.associate { it.packageName to labels(it.packageName) })
    }

    companion object {
        /** Set at the first connection of this process and never cleared. */
        @Volatile private var everConnected = false

        /** The bound listener, if any. */
        @Volatile var instance: CompanionNotificationListener? = null
            private set

        private val mutableChanges = MutableStateFlow(0)

        /** Counts up on every change; a slow reader sees only the latest. Zero until the first one. */
        val changes: StateFlow<Int> = mutableChanges

        private fun changed() = mutableChanges.update { it + 1 }

        /** The Money sources' active notifications; empty while the listener is not bound. Not for the main thread. */
        fun readMoney(sources: Set<String>): List<MoneyNoticeWire> = instance?.moneyRead(sources).orEmpty()

        /** Asks the collector to run again, as when the user's choices change. */
        fun requestSnapshot() = changed()

        /**
         * What the PCs should now have, from the apps [isForwarded] lets through, or null to leave
         * it as it is. Not for the main thread.
         */
        fun snapshot(isForwarded: (String) -> Boolean, choicesReadable: Boolean): Snapshot {
            val listener = instance
            val read = listener?.read(isForwarded)
            val items = notificationsToSend(everConnected, listener != null, choicesReadable) { read?.items }
            items?.let { Log.i(TAG, "snapshot count=${it.size}") }
            return Snapshot(items, read?.seen.orEmpty())
        }
    }
}
