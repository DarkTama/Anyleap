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
import dev.anyleap.companion.data.SessionEvent
import dev.anyleap.companion.data.SessionState
import dev.anyleap.companion.ui.camera.CameraPermissionActivity
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch

private const val ASK_CHANNEL = "camera-requests"
private const val USE_CHANNEL = "camera"
private const val ASK_ID = 4
private const val USE_ID = 5

private const val ACTION_DECLINE = "dev.anyleap.companion.CAMERA_DECLINE"
private const val ACTION_STOP = "dev.anyleap.companion.CAMERA_STOP"
internal const val EXTRA_PC = "pc"
internal const val EXTRA_TOKEN = "token"

/** The question to the user and the notice of a running session. */
class CameraNotices(private val context: Context) {
    private val manager = context.getSystemService(NotificationManager::class.java)

    init {
        manager.createNotificationChannel(NotificationChannel(ASK_CHANNEL, "Camera requests", NotificationManager.IMPORTANCE_HIGH))
        manager.createNotificationChannel(NotificationChannel(USE_CHANNEL, "Camera in use", NotificationManager.IMPORTANCE_LOW))
    }

    /** False: a question would not be seen, so the PC is told at once. */
    fun canAsk(): Boolean = NotificationManagerCompat.from(context).areNotificationsEnabled() &&
        manager.getNotificationChannel(ASK_CHANNEL)?.importance != NotificationManager.IMPORTANCE_NONE

    fun ask(name: String, pcId: String, token: Int) {
        fun put(intent: Intent) = intent.putExtra(EXTRA_PC, pcId).putExtra(EXTRA_TOKEN, token)
        val flags = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        // The token is the request code: two questions never share a PendingIntent. Both targets
        // are explicit and not exported.
        val granted = context.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED
        val start = if (granted) {
            PendingIntent.getForegroundService(context, token, put(Intent(context, CameraService::class.java)), flags)
        } else {
            PendingIntent.getActivity(context, token, put(Intent(context, CameraPermissionActivity::class.java)), flags)
        }
        val decline = PendingIntent.getBroadcast(
            context, token, put(Intent(context, CameraActionReceiver::class.java).setAction(ACTION_DECLINE)), flags,
        )
        val notice = NotificationCompat.Builder(context, ASK_CHANNEL)
            .setSmallIcon(R.drawable.ic_alert)
            .setContentTitle("Camera request from $name")
            .setContentText("Start it only if you asked on that PC.")
            // While the screen is shared Android 15 and newer hides a private notice, its buttons
            // too: the camera could then not be started.
            .setVisibility(if (screenShared()) NotificationCompat.VISIBILITY_PUBLIC else NotificationCompat.VISIBILITY_PRIVATE)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            // Android 12 and newer: the phone has to be unlocked to start the camera.
            .addAction(NotificationCompat.Action.Builder(0, "Start camera", start).setAuthenticationRequired(true).build())
            .addAction(0, "Decline", decline)
            // The PC gives up after 60 s; this is for a process that died in between.
            .setTimeoutAfter(65_000)
            .build()
        try {
            NotificationManagerCompat.from(context).notify(ASK_ID, notice)
        } catch (e: SecurityException) {
            Log.i(CAMERA_TAG, "question not shown")
        }
    }

    private fun screenShared() = (context.applicationContext as CompanionApp).screen.state.value
        .let { it is SessionState.Running || it is SessionState.Waiting }

    fun cancelAsk() = manager.cancel(ASK_ID)

    /** While a session runs or waits. */
    fun inUse(name: String, waiting: Boolean): Notification = NotificationCompat.Builder(context, USE_CHANNEL)
        .setSmallIcon(R.drawable.ic_pc)
        .setContentTitle(if (waiting) "Waiting for $name" else "Camera in use by $name")
        .addAction(
            0, "Stop",
            PendingIntent.getBroadcast(
                context, 0, Intent(context, CameraActionReceiver::class.java).setAction(ACTION_STOP),
                PendingIntent.FLAG_IMMUTABLE,
            ),
        )
        .setOngoing(true)
        .setSilent(true)
        .setOnlyAlertOnce(true)
        .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
        .build()
}

/** Not exported: only the Decline and Stop buttons of the camera notices reach it. */
class CameraActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val camera = (context.applicationContext as CompanionApp).camera
        when (intent.action) {
            ACTION_STOP -> camera.on(SessionEvent.Stop)
            ACTION_DECLINE -> camera.on(
                SessionEvent.Declined(intent.getStringExtra(EXTRA_PC) ?: return, intent.getIntExtra(EXTRA_TOKEN, 0)),
            )
        }
    }
}

private val SessionState<*>.inSession get() = this is SessionState.Running || this is SessionState.Waiting

/**
 * Lives from the tap on **Start camera** until the session ends, waiting included: Android lets
 * the camera be opened again only inside a service started that way. Not exported.
 */
class CameraService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val camera get() = (application as CompanionApp).camera
    private val notices by lazy { CameraNotices(this) }
    private var watch: Job? = null
    private var lastStart = 0

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        lastStart = startId
        // First of all: a service started this way has to reach the foreground, also when the
        // tap turns out to be too late.
        if (!foreground()) {
            stopSelf(startId)
            return START_NOT_STICKY
        }
        val pc = intent?.getStringExtra(EXTRA_PC)
        if (pc != null) camera.on(SessionEvent.Tapped(pc, intent.getIntExtra(EXTRA_TOKEN, 0)))
        if (!camera.state.value.inSession) {
            Log.i(CAMERA_TAG, "tap for nothing")
            end()
        } else if (watch == null) {
            watch = scope.launch {
                camera.state.collect {
                    if (it.inSession) getSystemService(NotificationManager::class.java).notify(USE_ID, notice()) else end()
                }
            }
        }
        return START_NOT_STICKY
    }

    private fun notice(): Notification {
        val state = camera.state.value
        val name = when (state) {
            is SessionState.Running -> camera.name(state.pcId)
            is SessionState.Waiting -> camera.name(state.pcId)
            is SessionState.Asking -> camera.name(state.pcId)
            SessionState.Idle -> "a paired PC"
        }
        return notices.inUse(name, state is SessionState.Waiting)
    }

    private fun foreground(): Boolean = try {
        // The camera type is known from Android 11 on.
        val type = if (Build.VERSION.SDK_INT >= 30) ServiceInfo.FOREGROUND_SERVICE_TYPE_CAMERA else 0
        ServiceCompat.startForeground(this, USE_ID, notice(), type)
        true
    } catch (e: Exception) {
        // Android 14 refuses without the camera permission.
        Log.w(CAMERA_TAG, "foreground refused ${e.javaClass.simpleName}")
        camera.on(SessionEvent.Ended(null))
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
        // The system ended it: the camera goes too. A new question is left alone.
        if (camera.state.value.inSession) camera.on(SessionEvent.Ended(null))
        super.onDestroy()
    }

    companion object {
        fun start(context: Context, pcId: String, token: Int) = ContextCompat.startForegroundService(
            context,
            Intent(context, CameraService::class.java).putExtra(EXTRA_PC, pcId).putExtra(EXTRA_TOKEN, token),
        )
    }
}
