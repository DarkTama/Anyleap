package dev.anyleap.companion.platform

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.database.ContentObserver
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.provider.Settings
import androidx.core.content.ContextCompat
import dev.anyleap.companion.data.HelperState
import dev.anyleap.companion.data.Outcome
import dev.anyleap.companion.data.ReturnSchedule
import dev.anyleap.companion.data.VERDICT_MS
import dev.anyleap.companion.data.Wake
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

/**
 * Brings the phone helper back while the link service runs (SPEC-45 §4.2): it hears what may have
 * changed, and asks [ReturnSchedule] when to try. Every rule of whether it may is in `HelperSetup`.
 * Made only with the build flag. Logs nothing of the network.
 */
class HelperKeeper(private val context: Context, private val control: HelperControl, paired: () -> Boolean) {
    private val setup = control.setup
    private val schedule = ReturnSchedule(paired)
    private val wakes = control.wakes
    private val connectivity = context.getSystemService(ConnectivityManager::class.java)

    /** Runs until cancelled. */
    suspend fun run(): Unit = coroutineScope {
        var lastNetwork: String? = null
        val networks = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) {
                setup.networkArrived()
                wakes.trySend(Wake.Network)
            }

            override fun onLost(network: Network) {
                setup.wifiLost()
                lastNetwork = null
                wakes.trySend(Wake.Network)
            }

            override fun onLinkPropertiesChanged(network: Network, link: LinkProperties) {
                // Also fires for changes that leave it the same network.
                val now = control.network()
                if (now != lastNetwork) {
                    lastNetwork = now
                    wakes.trySend(Wake.Network)
                }
            }
        }
        var wifiDebugging = control.wifiDebugging()
        val settings = object : ContentObserver(Handler(Looper.getMainLooper())) {
            override fun onChange(selfChange: Boolean) {
                val now = control.wifiDebugging()
                if (now != wifiDebugging) {
                    wifiDebugging = now
                    setup.wifiDebuggingChanged()
                    // A 0 is judged a moment later: the network may be reported gone after it.
                    launch {
                        delay(VERDICT_MS + 100)
                        setup.judge()
                        wakes.send(Wake.Judged)
                    }
                    setup.judge() // a 1 by hand counts at once
                }
                wakes.trySend(Wake.Setting)
            }
        }
        val screen = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                if (intent.action == Intent.ACTION_SCREEN_OFF) {
                    schedule.screenOff(SystemClock.elapsedRealtime())
                } else {
                    wakes.trySend(Wake.ScreenOn)
                }
            }
        }
        connectivity.registerNetworkCallback(
            NetworkRequest.Builder()
                .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
                .removeCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                .build(),
            networks,
        )
        for (name in listOf(Settings.Global.ADB_ENABLED, WIFI_SETTING)) {
            context.contentResolver.registerContentObserver(Settings.Global.getUriFor(name), false, settings)
        }
        ContextCompat.registerReceiver(
            context, screen,
            IntentFilter(Intent.ACTION_SCREEN_ON).apply { addAction(Intent.ACTION_SCREEN_OFF) },
            ContextCompat.RECEIVER_NOT_EXPORTED,
        )
        try {
            // Also after a set-up by hand: from then on it is looked after.
            launch { setup.state.filter { it == HelperState.Ready }.collect { wakes.send(Wake.Ready) } }
            // The start of the service: a restart of the phone, an app update, a new process.
            wakes.send(Wake.Start)
            while (true) {
                val wait = schedule.dueAtMs?.let { (it - SystemClock.elapsedRealtime()).coerceAtLeast(0) }
                val wake = if (wait == null) wakes.receive() else withTimeoutOrNull(wait) { wakes.receive() }
                if (wake != null) schedule.wake(wake, SystemClock.elapsedRealtime())
                if (schedule.take(SystemClock.elapsedRealtime())) {
                    val outcome = withContext(Dispatchers.IO) { attempt() }
                    schedule.done(outcome, SystemClock.elapsedRealtime())
                }
            }
        } finally {
            connectivity.unregisterNetworkCallback(networks)
            context.contentResolver.unregisterContentObserver(settings)
            context.unregisterReceiver(screen)
        }
    }

    private fun attempt(): Outcome {
        val outcome = when {
            setup.restart(asked = false) -> Outcome.Ready
            setup.state.value is HelperState.Failed -> Outcome.Failed
            else -> Outcome.Idle
        }
        // After a failure the pause holds for every visit.
        if (outcome != Outcome.Failed) setup.refreshKey()
        return outcome
    }
}
