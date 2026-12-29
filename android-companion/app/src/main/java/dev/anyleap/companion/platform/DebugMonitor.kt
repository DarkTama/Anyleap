package dev.anyleap.companion.platform

import android.content.Context
import android.database.ContentObserver
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.provider.Settings
import dev.anyleap.companion.data.ADB_GRACE_MS
import dev.anyleap.companion.data.DebugVerdict
import dev.anyleap.companion.data.ForeignWatch
import dev.anyleap.companion.data.OwnAdb
import dev.anyleap.companion.data.noticeActive
import dev.anyleap.companion.data.stateForPcs
import dev.anyleap.companion.data.unveiled
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import uniffi.anyleap_proto.DebugStateWire
import uniffi.anyleap_proto.LinkState

private const val USB_SETTING = "adb_enabled"

/** What the app shows and tells the PCs about debugging on this phone. */
data class DebugView(
    val verdict: DebugVerdict = DebugVerdict.Quiet,
    /** Identifies one foreign occurrence, so a dismissed warning stays dismissed. */
    val occurrence: Long? = null,
    val usbEnabled: Boolean = false,
    val wifiEnabled: Boolean = false,
    /** False until the settings were read: nothing is claimed about debugging before that. */
    val known: Boolean = false,
)

/** Reads debugging settings and the system notice, judges them, and tells the PCs. */
class DebugMonitor(
    private val context: Context,
    private val link: Link,
    /** The listener's view: is the system's debugging notice up? */
    private val notice: StateFlow<Boolean>,
    private val view: MutableStateFlow<DebugView>,
) {
    private val settings = MutableStateFlow(read())
    private val port = MutableStateFlow<Int?>(null)
    private val portFinder = DebugPortFinder(context) { port.value = it }
    private val watch = ForeignWatch(OwnAdb.shared)

    private val observer = object : ContentObserver(Handler(Looper.getMainLooper())) {
        override fun onChange(selfChange: Boolean) {
            // Debugging was toggled: the port may be another one now.
            portFinder.stop()
            settings.value = read()
        }
    }

    private fun read(): Pair<Boolean, Boolean> {
        fun on(name: String) = Settings.Global.getInt(context.contentResolver, name, 0) == 1
        return on(USB_SETTING) to on(WIFI_SETTING)
    }

    /** Runs until cancelled. */
    suspend fun run() {
        val resolver = context.contentResolver
        for (name in listOf(USB_SETTING, WIFI_SETTING)) {
            resolver.registerContentObserver(Settings.Global.getUriFor(name), false, observer)
        }
        settings.value = read()
        try {
            val links = combine(link.signals, link.states) { signals, states ->
                val online = states.count { it.value is LinkState.Online }
                online to signals.presence.isNotEmpty()
            }.distinctUntilChanged() // signals also change with every latency sample
            var sent: DebugStateWire? = null
            val readings = combine(settings, notice, port, links) { s, posted, port, online -> Reading(s, posted, port, online) }
            // Also when a visit of the Companion's own ends: what was held back is sent then.
            combine(readings, OwnAdb.shared.veil, ::Pair)
                .collectLatest { (reading, veiled) ->
                    val (enabled, posted, port, links) = reading
                    if (unveiled(veiled, enabled, ::read) == null) {
                        if (!veiled) settings.value = read()
                        return@collectLatest
                    }
                    val (usb, wifi) = enabled
                    if (!wifi) portFinder.stop() else if (port == null) portFinder.start()
                    val active = noticeActive(posted, usb, wifi)
                    while (true) {
                        val now = SystemClock.elapsedRealtime()
                        val verdict = watch.update(active, links.first, links.second, now)
                        view.value = DebugView(verdict, watch.unclaimedSinceMs, usb, wifi, known = true)
                        val state = DebugStateWire(
                            usb, wifi, active, port?.takeIf { wifi }?.toUShort(), verdict == DebugVerdict.Foreign,
                        )
                        stateForPcs(state, sent, veiled)?.let { link.sendDebugState(it.also { new -> sent = new }) }
                        // Nothing else may happen when the grace period runs out, so wake up for it.
                        val since = watch.unclaimedSinceMs
                        if (since == null || verdict == DebugVerdict.Foreign) break
                        delay(since + ADB_GRACE_MS - now)
                    }
                }
        } finally {
            resolver.unregisterContentObserver(observer)
            portFinder.stop()
            view.value = DebugView()
        }
    }

    private data class Reading(
        val enabled: Pair<Boolean, Boolean>,
        val posted: Boolean,
        val port: Int?,
        val links: Pair<Int, Boolean>,
    )
}
