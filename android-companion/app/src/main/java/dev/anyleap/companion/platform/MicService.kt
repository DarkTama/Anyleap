package dev.anyleap.companion.platform

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import dev.anyleap.companion.CompanionApp
import dev.anyleap.companion.R
import dev.anyleap.companion.data.MicEvent
import dev.anyleap.companion.data.MicState
import dev.anyleap.companion.data.SessionState
import dev.anyleap.companion.ui.mic.MicPermissionActivity
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch

private const val ASK_CHANNEL = "microphone-requests"
private const val USE_CHANNEL = "microphone"
private const val ASK_ID = 12
private const val USE_ID = 13

internal const val MIC_ACTION_ALLOW = "dev.anyleap.companion.MIC_ALLOW"
internal const val ACTION_MIC_DECLINE = "dev.anyleap.companion.MIC_DECLINE"
internal const val ACTION_MIC_STOP = "dev.anyleap.companion.MIC_STOP"
internal const val EXTRA_GEN = "gen"

/** The question to the user and the notice of a running microphone session (SPEC-51). */
class MicNotices(private val context: Context) {
    private val manager = context.getSystemService(NotificationManager::class.java)

    init {
        manager.createNotificationChannel(
            NotificationChannel(ASK_CHANNEL, "Microphone requests", NotificationManager.IMPORTANCE_HIGH),
        )
        manager.createNotificationChannel(
            NotificationChannel(USE_CHANNEL, "Microphone", NotificationManager.IMPORTANCE_LOW),
        )
    }

    /** False: a question would not be seen, so the PC is told at once. */
    fun canAsk(): Boolean = NotificationManagerCompat.from(context).areNotificationsEnabled() &&
        manager.getNotificationChannel(ASK_CHANNEL)?.importance != NotificationManager.IMPORTANCE_NONE

    fun ask(name: String, pcId: String, token: Int, rightOn: Boolean) {
        val flags = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        val granted = context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
        // Both targets are explicit and not exported.
        val allow = if (granted) {
            PendingIntent.getForegroundService(
                context,
                token,
                Intent(context, MicService::class.java)
                    .setAction(MIC_ACTION_ALLOW)
                    .putExtra(EXTRA_PC, pcId)
                    .putExtra(EXTRA_TOKEN, token),
                flags,
            )
        } else {
            PendingIntent.getActivity(
                context,
                token,
                Intent(context, MicPermissionActivity::class.java)
                    .putExtra(EXTRA_PC, pcId)
                    .putExtra(EXTRA_TOKEN, token),
                flags,
            )
        }
        val decline = PendingIntent.getBroadcast(
            context,
            token,
            Intent(context, MicActionReceiver::class.java)
                .setAction(ACTION_MIC_DECLINE)
                .putExtra(EXTRA_PC, pcId)
                .putExtra(EXTRA_TOKEN, token),
            flags,
        )
        val title = if (rightOn) "Allow microphone for $name" else "Microphone request from $name"
        val text = if (rightOn) "$name asks to use this phone's microphone." else "Send this phone's microphone to $name?"
        val notice = NotificationCompat.Builder(context, ASK_CHANNEL)
            .setSmallIcon(R.drawable.ic_alert)
            .setContentTitle(title)
            .setContentText(text)
            .setVisibility(if (screenShared()) NotificationCompat.VISIBILITY_PUBLIC else NotificationCompat.VISIBILITY_PRIVATE)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            // Unlocked to allow: a microphone started from the lock screen is refused by Android.
            .addAction(NotificationCompat.Action.Builder(0, "Allow", allow).setAuthenticationRequired(true).build())
            .addAction(0, "Decline", decline)
            // The PC gives up after 55 s; this is for a process that died in between.
            .setTimeoutAfter(65_000)
            .build()
        try {
            NotificationManagerCompat.from(context).notify(ASK_ID, notice)
        } catch (e: SecurityException) {
            Log.i(MIC_TAG, "ask not shown")
        }
    }

    private fun screenShared() = (context.applicationContext as CompanionApp).screen.state.value
        .let { it is SessionState.Running || it is SessionState.Waiting }

    fun cancelAsk() = manager.cancel(ASK_ID)

    /** While a session runs or waits for its PC. Public, with Stop. */
    fun inUse(name: String, waiting: Boolean): Notification = NotificationCompat.Builder(context, USE_CHANNEL)
        .setSmallIcon(R.drawable.ic_pc)
        .setContentTitle(if (waiting) "Waiting for $name" else "Microphone sent to $name")
        .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
        .addAction(
            0,
            "Stop",
            PendingIntent.getBroadcast(
                context,
                0,
                Intent(context, MicActionReceiver::class.java).setAction(ACTION_MIC_STOP),
                PendingIntent.FLAG_IMMUTABLE,
            ),
        )
        .setOngoing(true)
        .setSilent(true)
        .setOnlyAlertOnce(true)
        .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
        .build()
}

/** Not exported: only the Decline and Stop buttons of the microphone notices reach it. */
class MicActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val mic = (context.applicationContext as CompanionApp).mic
        when (intent.action) {
            ACTION_MIC_STOP -> mic.on(MicEvent.Stop)
            ACTION_MIC_DECLINE -> mic.on(
                MicEvent.Declined(intent.getStringExtra(EXTRA_PC) ?: return, intent.getIntExtra(EXTRA_TOKEN, 0)),
            )
        }
    }
}

private val MicState.inSession get() = this is MicState.Starting || this is MicState.Live || this is MicState.Waiting

/**
 * Lives while the phone's microphone is opened, waiting for its PC included (SPEC-51).
 * A microphone service must be of type `microphone` from Android 14 on, and must be started
 * by a user action when Android refuses background starts. Not exported.
 */
class MicService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val mic get() = (application as CompanionApp).mic
    private val notices by lazy { MicNotices(this) }
    private var watch: Job? = null
    private var lastStart = 0

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        lastStart = startId
        val gen = intent?.getIntExtra(EXTRA_GEN, 0) ?: 0
        val pc = intent?.getStringExtra(EXTRA_PC)
        val token = intent?.getIntExtra(EXTRA_TOKEN, 0) ?: 0
        val allow = pc != null && intent?.action == MIC_ACTION_ALLOW
        // First of all: a service started this way must reach the foreground.
        if (!foreground(if (allow) pc else null, token)) {
            stopSelf(startId)
            return START_NOT_STICKY
        }
        if (allow) mic.on(MicEvent.Allowed(pc!!, token))
        if (gen != 0) mic.serviceStarted(gen)
        if (!mic.state.value.inSession) {
            Log.i(MIC_TAG, "service for nothing")
            end()
        } else if (watch == null) {
            watch = scope.launch {
                mic.state.collect {
                    if (it.inSession) {
                        getSystemService(NotificationManager::class.java).notify(USE_ID, notice())
                    } else {
                        end()
                    }
                }
            }
        }
        return START_NOT_STICKY
    }

    private fun notice(): Notification {
        val state = mic.state.value
        val pcId = when (state) {
            is MicState.Starting -> state.pcId
            is MicState.Live -> state.pcId
            is MicState.Waiting -> state.pcId
            is MicState.Asking -> state.pcId
            MicState.Idle -> null
        }
        val name = if (pcId != null) mic.name(pcId) else "a paired PC"
        return notices.inUse(name, state is MicState.Waiting)
    }

    private fun foreground(pc: String?, token: Int): Boolean = try {
        // The microphone type is known from Android 11 on.
        val type = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
        } else {
            0
        }
        ServiceCompat.startForeground(this, USE_ID, notice(), type)
        alive = true
        true
    } catch (e: Exception) {
        // Android 14 refuses without RECORD_AUDIO or from the background.
        alive = false
        Log.w(MIC_TAG, "foreground refused ${e.javaClass.simpleName}")
        mic.serviceRefused(pc, token)
        false
    }

    /** Only up to the last start seen: one still on its way keeps the service. */
    private fun end() {
        alive = false
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        stopSelf(lastStart)
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onDestroy() {
        alive = false
        scope.cancel()
        // The system ended it: the microphone goes too.
        if (mic.state.value.inSession) mic.on(MicEvent.Ended(null))
        super.onDestroy()
    }

    companion object {
        /** True while this service is in the foreground for the current session (main or any thread). */
        @Volatile
        private var alive = false

        fun isAlive(): Boolean = alive

        fun start(context: Context, gen: Int) = ContextCompat.startForegroundService(
            context,
            Intent(context, MicService::class.java).setAction(ACTION_MIC_START).putExtra(EXTRA_GEN, gen),
        )

        /** The user's tap on Allow (from the notification or the permission screen): start before it closes. */
        fun startAllow(context: Context, pcId: String, token: Int) = ContextCompat.startForegroundService(
            context,
            Intent(context, MicService::class.java)
                .setAction(MIC_ACTION_ALLOW)
                .putExtra(EXTRA_PC, pcId)
                .putExtra(EXTRA_TOKEN, token),
        )

        const val ACTION_MIC_START = "dev.anyleap.companion.MIC_START"
    }
}
