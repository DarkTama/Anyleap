package dev.anyleap.companion.platform

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.os.IBinder
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import dev.anyleap.companion.CompanionApp
import dev.anyleap.companion.MainActivity
import dev.anyleap.companion.R
import dev.anyleap.companion.data.linkSummary
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.launch

private const val CHANNEL = "link"
private const val NOTIFICATION_ID = 1
private const val TAG = "AnyLeapLink"

/** Keeps the process, and so the links, alive while at least one PC is paired. */
class LinkService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val app get() = application as CompanionApp
    private lateinit var bleKeepAlive: BleKeepAlive

    private val network = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            Log.i(TAG, "networkAvailable -> nudge")
            app.link.nudge()
        }
    }

    private val screenOn = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action == Intent.ACTION_SCREEN_ON) {
                Log.i(TAG, "screenOn -> nudge")
                app.link.nudge()
            }
        }
    }

    override fun onCreate() {
        super.onCreate()
        Log.i(TAG, "onCreate")
        bleKeepAlive = BleKeepAlive(this)
        bleKeepAlive.start()
        getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL, "Connection", NotificationManager.IMPORTANCE_LOW),
        )
        ServiceCompat.startForeground(
            this, NOTIFICATION_ID, notification(linkSummary(emptyList(), emptyMap())),
            ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE,
        )
        getSystemService(ConnectivityManager::class.java).registerNetworkCallback(
            // The LAN, whether or not it reaches the internet.
            NetworkRequest.Builder()
                .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
                .removeCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                .build(),
            network,
        )
        ContextCompat.registerReceiver(
            this, screenOn, IntentFilter(Intent.ACTION_SCREEN_ON), ContextCompat.RECEIVER_NOT_EXPORTED,
        )
        scope.launch {
            // The first value restores every paired PC after a reboot or process death.
            app.pcStore.changes.collect {
                app.link.sync()
                if (it.isEmpty()) stopSelf()
            }
        }
        scope.launch {
            combine(app.pcStore.changes, app.link.states) { pcs, states ->
                val onlineCount = pcs.count { states[it.pcId] is uniffi.anyleap_proto.LinkState.Online }
                Triple(pcs.size, onlineCount, linkSummary(pcs, states))
            }.distinctUntilChanged().collect { (pcCount, onlineCount, summary) ->
                Log.i(TAG, "linkState pcs=$pcCount online=$onlineCount")
                getSystemService(NotificationManager::class.java).notify(NOTIFICATION_ID, notification(summary))
            }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        Log.i(TAG, "onStartCommand startId=$startId")
        bleKeepAlive.refresh()
        return START_STICKY
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onDestroy() {
        Log.i(TAG, "onDestroy")
        bleKeepAlive.stop()
        getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(network)
        unregisterReceiver(screenOn)
        scope.cancel()
        super.onDestroy()
    }

    private fun notification(text: String): Notification {
        val open = PendingIntent.getActivity(
            this, 0,
            Intent(this, MainActivity::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE,
        )
        return NotificationCompat.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_pc)
            .setContentTitle(text)
            .setContentIntent(open)
            .setOngoing(true)
            .setSilent(true)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .build()
    }

    companion object {
        /** Call only from the foreground or from the boot broadcast. */
        fun start(context: Context) {
            val app = context.applicationContext as CompanionApp
            if (app.pcStore.list().isNotEmpty()) {
                ContextCompat.startForegroundService(context, Intent(context, LinkService::class.java))
            }
        }
    }
}
