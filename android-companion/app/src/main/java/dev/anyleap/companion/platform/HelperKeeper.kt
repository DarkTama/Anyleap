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
import android.net.Uri
import android.os.Handler
import android.os.HandlerThread
import android.os.SystemClock
import android.provider.Settings
import androidx.core.content.ContextCompat
import dev.anyleap.companion.data.HelperState
import dev.anyleap.companion.data.ReturnDriver
import dev.anyleap.companion.data.Returns
import dev.anyleap.companion.data.Wake
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

/**
 * Brings the phone helper back while the link service runs (SPEC-45 §4.2): it hears what may have
 * changed and passes it to [ReturnDriver]. Every rule of whether it may is in `HelperSetup`. Made
 * only with the build flag. Nothing here works on the main thread. Logs nothing of the network.
 */
class HelperKeeper(private val context: Context, private val control: HelperControl, private val paired: () -> Boolean) {
    private val setup = control.setup
    private val driver = ReturnDriver(
        object : Returns {
            override fun wifiDebugging() = control.wifiDebugging()
            override fun changed() = setup.wifiDebuggingChanged()
            override fun judge() = setup.judge()
            override fun restart() = setup.restart(asked = false)
            override fun failed() = setup.state.value is HelperState.Failed
            override fun refreshKey() = setup.refreshKey()
        },
        paired,
        SystemClock::elapsedRealtime,
    )
    private val wakes = control.wakes
    private val connectivity = context.getSystemService(ConnectivityManager::class.java)

    /** Runs until cancelled. */
    suspend fun run(): Unit = withContext(Dispatchers.IO) {
        // The observer's thread: it goes on while a try blocks, so the user's switching is heard at once.
        val thread = HandlerThread("helper-keeper").apply { start() }
        val handler = Handler(thread.looper)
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
        val settings = object : ContentObserver(handler) {
            override fun onChange(selfChange: Boolean, uri: Uri?) {
                if (uri != Settings.Global.getUriFor(WIFI_SETTING)) {
                    wakes.trySend(Wake.Setting)
                    return
                }
                val now = control.wifiDebugging()
                if (now == wifiDebugging) return
                wifiDebugging = now
                driver.settingChanged()?.let(wakes::trySend)
            }
        }
        val screen = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                if (intent.action == Intent.ACTION_SCREEN_OFF) {
                    driver.screenOff()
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
            handler,
        )
        for (name in listOf(Settings.Global.ADB_ENABLED, WIFI_SETTING, Settings.Global.DEVELOPMENT_SETTINGS_ENABLED)) {
            context.contentResolver.registerContentObserver(Settings.Global.getUriFor(name), false, settings)
        }
        ContextCompat.registerReceiver(
            context, screen,
            IntentFilter(Intent.ACTION_SCREEN_ON).apply { addAction(Intent.ACTION_SCREEN_OFF) },
            ContextCompat.RECEIVER_NOT_EXPORTED,
        )
        setup.listening = paired()
        try {
            // Also after a set-up by hand: from then on it is looked after.
            launch { setup.state.filter { it == HelperState.Ready }.collect { wakes.send(Wake.Ready) } }
            // The start of the service: a restart of the phone, an app update, a new process.
            wakes.send(Wake.Start)
            while (true) {
                val wait = driver.nextAtMs()?.let { (it - SystemClock.elapsedRealtime()).coerceAtLeast(0) }
                val wake = if (wait == null) wakes.receive() else withTimeoutOrNull(wait) { wakes.receive() }
                if (wake != null) driver.wake(wake)
                setup.listening = paired()
                if (driver.take()) {
                    launch {
                        driver.attempt()
                        wakes.send(Wake.Ready) // the next time to wait for is new
                    }
                }
            }
        } finally {
            connectivity.unregisterNetworkCallback(networks)
            context.contentResolver.unregisterContentObserver(settings)
            context.unregisterReceiver(screen)
            thread.quitSafely()
            setup.listening = false
        }
    }
}
