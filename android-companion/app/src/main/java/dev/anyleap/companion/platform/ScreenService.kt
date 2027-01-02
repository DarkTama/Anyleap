package dev.anyleap.companion.platform

import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.media.projection.MediaProjectionManager
import android.os.IBinder
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import androidx.core.content.IntentCompat
import dev.anyleap.companion.CompanionApp
import dev.anyleap.companion.R
import dev.anyleap.companion.data.SessionEvent
import dev.anyleap.companion.data.SessionState
import dev.anyleap.companion.ui.screen.ScreenConsentActivity
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch

private const val ASK_CHANNEL = "screen-requests"
private const val USE_CHANNEL = "screen"
private const val ASK_ID = 6
private const val USE_ID = 7
/** Of a session through the phone helper, which has no service of its own. */
private const val MIRROR_ID = 9
/** Of a Flex through the phone helper, which may run beside one. */
private const val FLEX_ID = 10

private const val ACTION_DECLINE = "dev.anyleap.companion.SCREEN_DECLINE"
private const val ACTION_STOP = "dev.anyleap.companion.SCREEN_STOP"
private const val ACTION_SWIPED = "dev.anyleap.companion.SCREEN_SWIPED"
private const val ACTION_FLEX_STOP = "dev.anyleap.companion.FLEX_STOP"
private const val ACTION_FLEX_SWIPED = "dev.anyleap.companion.FLEX_SWIPED"
private const val EXTRA_RESULT = "result"
private const val EXTRA_CONSENT = "consent"

/** The question to the user and the notice of a running session. */
class ScreenNotices(private val context: Context) {
    private val manager = context.getSystemService(NotificationManager::class.java)

    init {
        manager.createNotificationChannel(NotificationChannel(ASK_CHANNEL, "Screen requests", NotificationManager.IMPORTANCE_HIGH))
        manager.createNotificationChannel(NotificationChannel(USE_CHANNEL, "Screen shown", NotificationManager.IMPORTANCE_LOW))
    }

    /** False: a question would not be seen, so the PC is told at once. */
    fun canAsk(): Boolean = NotificationManagerCompat.from(context).areNotificationsEnabled() &&
        manager.getNotificationChannel(ASK_CHANNEL)?.importance != NotificationManager.IMPORTANCE_NONE

    fun ask(name: String, pcId: String, token: Int, sound: Boolean = false) {
        fun put(intent: Intent) = intent.putExtra(EXTRA_PC, pcId).putExtra(EXTRA_TOKEN, token)
        val flags = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        // The token is the request code: two questions never share a PendingIntent. Both targets
        // are explicit and not exported.
        // A clear task: one left behind, Android's question on it, would be brought back as it was.
        val consent = put(Intent(context, ScreenConsentActivity::class.java))
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
        val show = PendingIntent.getActivity(context, token, consent, flags)
        val decline = PendingIntent.getBroadcast(
            context, token, put(Intent(context, ScreenActionReceiver::class.java).setAction(ACTION_DECLINE)), flags,
        )
        // The meaning comes first: a line that is cut still says what is at stake.
        val text = if (sound) {
            "Everything on your screen is seen and its sound is sent, notifications too."
        } else {
            "Everything on your screen is seen, notifications too."
        }
        val notice = NotificationCompat.Builder(context, ASK_CHANNEL)
            .setSmallIcon(R.drawable.ic_alert)
            .setContentTitle("Screen request from $name")
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText("$text Start it only if you asked on that PC."))
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setContentIntent(show)
            // Android 12 and newer: the phone has to be unlocked to show the screen.
            .addAction(NotificationCompat.Action.Builder(0, "Show screen", show).setAuthenticationRequired(true).build())
            .addAction(0, "Decline", decline)
            // The PC gives up after 90 s; this is for a process that died in between.
            .setTimeoutAfter(95_000)
            .build()
        try {
            NotificationManagerCompat.from(context).notify(ASK_ID, notice)
        } catch (e: SecurityException) {
            Log.i(SCREEN_TAG, "question not shown")
        }
    }

    fun cancelAsk() = manager.cancel(ASK_ID)

    /** False: the notice of a session, and so its Stop, would not be seen. */
    fun canShow(): Boolean = NotificationManagerCompat.from(context).areNotificationsEnabled() &&
        manager.getNotificationChannel(USE_CHANNEL)?.importance != NotificationManager.IMPORTANCE_NONE

    /** While a session through the helper runs or waits. Android 14 lets it be swiped away. */
    fun mirror(name: String, waiting: Boolean, control: Boolean, sound: Boolean = false) {
        val swiped = PendingIntent.getBroadcast(
            context, 0, Intent(context, ScreenActionReceiver::class.java).setAction(ACTION_SWIPED),
            PendingIntent.FLAG_IMMUTABLE,
        )
        try {
            NotificationManagerCompat.from(context)
                .notify(MIRROR_ID, inUse(name, waiting, swiped, control, sound))
        } catch (e: SecurityException) {
            Log.i(SCREEN_TAG, "notice not shown")
        }
    }

    fun cancelMirror() = manager.cancel(MIRROR_ID)

    /** While a Flex through the helper runs or waits. Android 14 lets it be swiped away. */
    fun flex(name: String, waiting: Boolean) {
        fun action(word: String) = PendingIntent.getBroadcast(
            context, 0, Intent(context, ScreenActionReceiver::class.java).setAction(word),
            PendingIntent.FLAG_IMMUTABLE,
        )
        val notice = NotificationCompat.Builder(context, USE_CHANNEL)
            .setSmallIcon(R.drawable.ic_pc)
            .setContentTitle(if (waiting) "Waiting for $name" else "Flex used by $name")
            .setContentText("Apps run for that PC on a display of their own.")
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
            .addAction(0, "Stop", action(ACTION_FLEX_STOP))
            .setDeleteIntent(action(ACTION_FLEX_SWIPED))
            .setOngoing(true)
            .setSilent(true)
            .setOnlyAlertOnce(true)
            .build()
        try {
            NotificationManagerCompat.from(context).notify(FLEX_ID, notice)
        } catch (e: SecurityException) {
            Log.i(SCREEN_TAG, "notice not shown")
        }
    }

    fun cancelFlex() = manager.cancel(FLEX_ID)

    /** While a session runs or waits. */
    fun inUse(
        name: String, waiting: Boolean, swiped: PendingIntent? = null, control: Boolean = false, sound: Boolean = false,
    ): Notification = NotificationCompat.Builder(context, USE_CHANNEL)
        .setSmallIcon(R.drawable.ic_pc)
        .setContentTitle(
            when {
                waiting -> "Waiting for $name"
                control && sound -> "Controlled by $name, with sound"
                control -> "Controlled by $name"
                sound -> "Screen and sound sent to $name"
                else -> "Screen seen by $name"
            },
        )
        // While the screen is shared Android 15 and newer hides the text and buttons of private
        // notices, also of the bundle it puts this one into: Stop has to stay in reach.
        .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
        .addAction(
            0, "Stop",
            PendingIntent.getBroadcast(
                context, 0, Intent(context, ScreenActionReceiver::class.java).setAction(ACTION_STOP),
                PendingIntent.FLAG_IMMUTABLE,
            ),
        )
        .setDeleteIntent(swiped)
        .setOngoing(true)
        .setSilent(true)
        .setOnlyAlertOnce(true)
        .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
        .build()
}

/** Not exported: only the buttons of the screen notices and a swipe reach it. */
class ScreenActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val app = context.applicationContext as CompanionApp
        val screen = app.screen
        when (intent.action) {
            ACTION_FLEX_STOP -> app.flex.on(SessionEvent.Stop)
            ACTION_FLEX_SWIPED -> app.flex.showNotice()
            ACTION_STOP -> screen.on(SessionEvent.Stop)
            ACTION_SWIPED -> screen.showNotice()
            ACTION_DECLINE -> screen.on(
                SessionEvent.Declined(intent.getStringExtra(EXTRA_PC) ?: return, intent.getIntExtra(EXTRA_TOKEN, 0)),
            )
        }
    }
}

private val SessionState<*>.inSession get() = this is SessionState.Running || this is SessionState.Waiting

/**
 * Lives from Android's consent until the session ends, waiting included: a projection needs a
 * foreground service of its type. Not exported.
 */
class ScreenService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val screen get() = (application as CompanionApp).screen
    private val notices by lazy { ScreenNotices(this) }
    private var watch: Job? = null
    private var lastStart = 0

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        lastStart = startId
        // First of all: a service started this way has to reach the foreground, and Android 14
        // gives the projection only to one that is there.
        if (!foreground()) {
            stopSelf(startId)
            return START_NOT_STICKY
        }
        val pc = intent?.getStringExtra(EXTRA_PC)
        val consent = intent?.let { IntentCompat.getParcelableExtra(it, EXTRA_CONSENT, Intent::class.java) }
        if (pc != null && consent != null) {
            // Used once, and not kept.
            intent.removeExtra(EXTRA_CONSENT)
            screen.granted(pc, intent.getIntExtra(EXTRA_TOKEN, 0)) {
                getSystemService(MediaProjectionManager::class.java)
                    .getMediaProjection(intent.getIntExtra(EXTRA_RESULT, Activity.RESULT_CANCELED), consent)
            }
        }
        if (!screen.state.value.inSession) {
            Log.i(SCREEN_TAG, "consent for nothing")
            end()
        } else if (watch == null) {
            watch = scope.launch {
                screen.state.collect {
                    if (it.inSession) getSystemService(NotificationManager::class.java).notify(USE_ID, notice()) else end()
                }
            }
        }
        return START_NOT_STICKY
    }

    private fun notice(): Notification {
        val state = screen.state.value
        val name = when (state) {
            is SessionState.Running -> screen.name(state.pcId)
            is SessionState.Waiting -> screen.name(state.pcId)
            is SessionState.Asking -> screen.name(state.pcId)
            SessionState.Idle -> "a paired PC"
        }
        return notices.inUse(name, state is SessionState.Waiting)
    }

    private fun foreground(): Boolean = try {
        ServiceCompat.startForeground(this, USE_ID, notice(), ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)
        true
    } catch (e: Exception) {
        // Android 14 refuses without a consent.
        Log.w(SCREEN_TAG, "foreground refused ${e.javaClass.simpleName}")
        screen.on(SessionEvent.Ended(null))
        false
    }

    /** Only up to the last start seen: one still on its way keeps the service. */
    private fun end() {
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        stopSelf(lastStart)
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onDestroy() {
        scope.cancel()
        // The system ended it: the projection goes too. A new question is left alone.
        if (screen.state.value.inSession) screen.on(SessionEvent.Ended(null))
        super.onDestroy()
    }

    companion object {
        fun start(context: Context, pcId: String, token: Int, result: Int, consent: Intent) =
            ContextCompat.startForegroundService(
                context,
                Intent(context, ScreenService::class.java).putExtra(EXTRA_PC, pcId).putExtra(EXTRA_TOKEN, token)
                    .putExtra(EXTRA_RESULT, result).putExtra(EXTRA_CONSENT, consent),
            )
    }
}
