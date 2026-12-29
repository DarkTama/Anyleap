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
import android.os.BatteryManager
import android.os.IBinder
import android.provider.Settings
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import dev.anyleap.companion.BuildConfig
import dev.anyleap.companion.CompanionApp
import dev.anyleap.companion.MainActivity
import dev.anyleap.companion.R
import dev.anyleap.companion.data.SessionEvent
import dev.anyleap.companion.data.SoundEvent
import dev.anyleap.companion.data.SoundState
import dev.anyleap.companion.data.DebugVerdict
import dev.anyleap.companion.data.dumpLine
import dev.anyleap.companion.data.linkSummary
import dev.anyleap.companion.data.linkText
import dev.anyleap.companion.data.ongoingText
import dev.anyleap.companion.data.overviewWire
import java.io.FileDescriptor
import java.io.PrintWriter
import uniffi.anyleap_proto.LinkState
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.launch

private const val CHANNEL = "link"
private const val NOTIFICATION_ID = 1
private const val SECURITY_CHANNEL = "security"
private const val WARNING_ID = 2
private const val TAG = "AnyLeapLink"

/** Keeps the process, and so the links, alive while at least one PC is paired. */
class LinkService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val app get() = application as CompanionApp
    private lateinit var bleKeepAlive: BleKeepAlive
    private val collector by lazy { OverviewCollector(this) }
    @Volatile private var lastSummary: String = linkSummary(emptyList(), emptyMap())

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
        getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(SECURITY_CHANNEL, "Security", NotificationManager.IMPORTANCE_HIGH),
        )
        ContextCompat.registerReceiver(
            this, changes,
            IntentFilter(Intent.ACTION_BATTERY_CHANGED).apply {
                addAction(Intent.ACTION_SCREEN_ON)
                addAction(Intent.ACTION_SCREEN_OFF)
                addAction(Intent.ACTION_USER_PRESENT)
            },
            ContextCompat.RECEIVER_NOT_EXPORTED,
        )
        scope.launch { repeatOverview() }
        scope.launch { DebugMonitor(this@LinkService, app.link, app.adbNotice, app.debug).run() }
        if (BuildConfig.HELPER) {
            scope.launch { HelperKeeper(this@LinkService, app.helper) { app.pcStore.list().isNotEmpty() }.run() }
        }
        scope.launch {
            app.debug.map { it.verdict == DebugVerdict.Foreign }.distinctUntilChanged().collect(::warn)
        }
        ContextCompat.registerReceiver(
            this, screenOn, IntentFilter(Intent.ACTION_SCREEN_ON), ContextCompat.RECEIVER_NOT_EXPORTED,
        )
        scope.launch {
            // The first value restores every paired PC after a reboot or process death.
            combine(app.pcStore.changes, app.unpairStore.changes, ::Pair).collect { (pcs, unpairs) ->
                app.link.sync()
                if (pcs.isEmpty() && unpairs.isEmpty()) stopSelf()
            }
        }
        scope.launch {
            combine(
                app.pcStore.changes, app.link.states, app.link.signals, app.unpairStore.changes,
                // Choices that cannot be read: nothing is sent, and the user has to be told.
                app.forwardingStore.blocked.map { it == null },
            ) { pcs, states, signals, unpairs, unreadable ->
                val onlineCount = pcs.count { states[it.pcId] is LinkState.Online }
                Triple(pcs.size, onlineCount, ongoingText(linkText(pcs, states, signals.presence, unpairs), unreadable))
            }.distinctUntilChanged().collect { (pcCount, onlineCount, summary) ->
                Log.i(TAG, "linkState pcs=$pcCount online=$onlineCount")
                lastSummary = summary
                getSystemService(NotificationManager::class.java).notify(NOTIFICATION_ID, notification(summary))
            }
        }
        scope.launch {
            val nm = getSystemService(NotificationManager::class.java)
            val soundNotices = SoundNotices(this@LinkService)
            app.sound.state.collect { st ->
                val active = st is SoundState.Playing || st is SoundState.Waiting
                if (active) {
                    val pcId = if (st is SoundState.Playing) st.pcId else (st as SoundState.Waiting).pcId
                    val pcName = app.sound.name(pcId)
                    val paused = st is SoundState.Playing && st.pausedByCall
                    nm.notify(SOUND_USE_ID, soundNotices.inUse(pcName, st is SoundState.Waiting, paused))
                    runCatching {
                        ServiceCompat.startForeground(
                            this@LinkService,
                            NOTIFICATION_ID,
                            notification(lastSummary),
                            ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE or ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK,
                        )
                    }
                } else {
                    nm.cancel(SOUND_USE_ID)
                    runCatching {
                        ServiceCompat.startForeground(
                            this@LinkService,
                            NOTIFICATION_ID,
                            notification(lastSummary),
                            ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE,
                        )
                    }
                }
            }
        }
        scope.launch {
            val nm = getSystemService(NotificationManager::class.java)
            val soundNotices = SoundNotices(this@LinkService)
            app.phoneSound.state.collect { st ->
                val active = st is SoundState.Playing || st is SoundState.Waiting
                if (active) {
                    val pcId = if (st is SoundState.Playing) st.pcId else (st as SoundState.Waiting).pcId
                    nm.notify(
                        PHONE_SOUND_USE_ID,
                        soundNotices.phoneSound(app.phoneSound.name(pcId), st is SoundState.Waiting),
                    )
                } else {
                    nm.cancel(PHONE_SOUND_USE_ID)
                }
            }
        }
    }

    /**
     * On connect and whenever a PC joins; every 30 s only while one is showing the Overview.
     * Battery and screen changes are sent by their receiver.
     */
    private suspend fun repeatOverview() {
        val online = app.link.states.map { states -> states.filterValues { it is LinkState.Online }.keys }
        combine(online, app.link.signals.map { it.anyWatching }, ::Pair).distinctUntilChanged()
            .collectLatest { (pcs, watched) ->
                if (pcs.isEmpty()) return@collectLatest
                sendOverview()
                while (watched) {
                    delay(30_000)
                    sendOverview()
                }
            }
    }

    private fun sendOverview() = app.link.sendOverview(overviewWire(collector.read()))

    private val changes = object : BroadcastReceiver() {
        private var battery: Pair<Int, Int>? = null

        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action == Intent.ACTION_BATTERY_CHANGED) {
                // Fires for every small voltage change: only level and status are worth sending.
                val now = intent.getIntExtra(BatteryManager.EXTRA_LEVEL, -1) to
                    intent.getIntExtra(BatteryManager.EXTRA_STATUS, -1)
                if (now == battery) return
                battery = now
            }
            if (app.link.states.value.values.any { it is LinkState.Online }) sendOverview()
        }
    }

    /** The warning that somebody else is using debugging: its own channel, because it alerts. */
    private fun warn(foreign: Boolean) {
        val manager = getSystemService(NotificationManager::class.java)
        if (!foreign) return manager.cancel(WARNING_ID)
        val settings = PendingIntent.getActivity(
            this, 1, Intent(Settings.ACTION_APPLICATION_DEVELOPMENT_SETTINGS), PendingIntent.FLAG_IMMUTABLE,
        )
        val open = PendingIntent.getActivity(
            this, 0,
            Intent(this, MainActivity::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE,
        )
        manager.notify(
            WARNING_ID,
            NotificationCompat.Builder(this, SECURITY_CHANNEL)
                .setSmallIcon(R.drawable.ic_alert)
                .setContentTitle("Another device is connected over debugging")
                .setContentText("It is not one of your PCs.")
                .setContentIntent(open)
                .addAction(0, "Open Developer options", settings)
                .setOnlyAlertOnce(true)
                .build(),
        )
    }

    /** `adb shell dumpsys activity service` (shell and system only): lets a PC recognise this phone. */
    override fun dump(fd: FileDescriptor?, writer: PrintWriter, args: Array<out String>?) {
        // Only what is already in memory: a dump must not touch the key or create an identity.
        app.link.fingerprint?.let { writer.println(dumpLine(it)) }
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
        unregisterReceiver(changes)
        warn(false)
        // No link, no camera, no screen, and no PC sound.
        app.camera.on(SessionEvent.Ended(null))
        app.screen.on(SessionEvent.Ended(null))
        app.flex.on(SessionEvent.Ended(null))
        app.sound.on(SoundEvent.Ended(null))
        app.phoneSound.on(SoundEvent.Ended(null))
        app.mic.on(dev.anyleap.companion.data.MicEvent.Ended(null))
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
            if (app.hasLinkWork) {
                ContextCompat.startForegroundService(context, Intent(context, LinkService::class.java))
            }
        }
    }
}
