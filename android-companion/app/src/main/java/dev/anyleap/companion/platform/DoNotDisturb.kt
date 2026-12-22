package dev.anyleap.companion.platform

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.NotificationManager.INTERRUPTION_FILTER_ALL
import android.app.NotificationManager.INTERRUPTION_FILTER_PRIORITY
import android.app.NotificationManager.INTERRUPTION_FILTER_UNKNOWN
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import dev.anyleap.companion.MainActivity
import dev.anyleap.companion.R
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withTimeoutOrNull
import uniffi.anyleap_proto.ActionResult
import uniffi.anyleap_proto.DndWire

/** What to report for the phone's filter, or null while it is not known. */
fun dndWire(filter: Int, access: Boolean): DndWire? =
    if (filter == INTERRUPTION_FILTER_UNKNOWN) null else DndWire(on = filter != INTERRUPTION_FILTER_ALL, canSet = access)

/** Whether the filter is the wanted state. An unknown filter is neither. */
fun filterMatches(filter: Int, wantOn: Boolean): Boolean =
    filter != INTERRUPTION_FILTER_UNKNOWN && (filter != INTERRUPTION_FILTER_ALL) == wantOn

/** The question to the user is moot once the phone is out of Do Not Disturb. */
fun requestNoticeObsolete(filter: Int): Boolean = filter == INTERRUPTION_FILTER_ALL

/** Polls until the filter is the wanted state; false once [timeoutMs] has passed. */
suspend fun settleFilter(read: () -> Int, wantOn: Boolean, timeoutMs: Long = 1500, stepMs: Long = 100): Boolean =
    withTimeoutOrNull(timeoutMs) {
        while (!filterMatches(read(), wantOn)) delay(stepMs)
        true
    } ?: false

/**
 * Switches Do Not Disturb for a PC. [set] only changes this app's own rule, so only the filter
 * read afterwards says what happened: Do Not Disturb the user (or another mode) turned on
 * stays on, and [request] then asks the user instead of reporting it as ended.
 */
class DoNotDisturb(
    private val read: () -> Int,
    private val access: () -> Boolean,
    private val set: (Int) -> Unit,
    private val askUser: (pcName: String) -> Unit,
    private val settle: suspend (wantOn: Boolean) -> Boolean,
) {
    /** One request at a time. */
    private val one = Mutex()

    suspend fun request(pcName: String, on: Boolean, askUser: Boolean): ActionResult = one.withLock {
        try {
            when {
                !access() -> ActionResult.NOT_ALLOWED
                filterMatches(read(), on) -> ActionResult.OK
                else -> {
                    set(if (on) INTERRUPTION_FILTER_PRIORITY else INTERRUPTION_FILTER_ALL)
                    when {
                        settle(on) -> ActionResult.OK
                        on -> ActionResult.FAILED
                        else -> {
                            if (askUser) this.askUser(pcName)
                            ActionResult.NEEDS_USER
                        }
                    }
                }
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            ActionResult.FAILED
        }
    }
}

/** The system side of Do Not Disturb. The access is the one an enabled notification listener has. */
class DndSystem(private val context: Context) {
    private val manager get() = context.getSystemService(NotificationManager::class.java)

    fun filter(): Int = manager.currentInterruptionFilter
    fun access(): Boolean = manager.isNotificationPolicyAccessGranted
    fun set(filter: Int) = manager.setInterruptionFilter(filter)

    val dnd = DoNotDisturb(::filter, ::access, ::set, ::post) { settleFilter(::filter, it) }

    /**
     * The system lets an app turn this off only by hand: say so. One notice for all PCs, so a new
     * request replaces the old one. The tap and the action both open the Do Not Disturb settings.
     */
    fun post(pcName: String) {
        if (Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) return
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL, "Requests from your PCs", NotificationManager.IMPORTANCE_DEFAULT),
        )
        // Explicit and immutable: nobody can retarget it.
        val open = PendingIntent.getActivity(
            context, 0, openDndSettingsIntent(context), PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val notice = NotificationCompat.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_alert)
            .setContentTitle("$pcName asks to turn off Do Not Disturb")
            .setContentText("Android only lets you turn this one off yourself.")
            .setContentIntent(open)
            .addAction(0, "Open settings", open)
            .setAutoCancel(true)
            .setTimeoutAfter(TIMEOUT_MS)
            .build()
        try {
            NotificationManagerCompat.from(context).notify(NOTICE_ID, notice)
        } catch (e: SecurityException) {
            // The permission went away since the check: the PC gets its answer anyway.
        }
    }

    fun cancelNotice() = manager.cancel(NOTICE_ID)

    companion object {
        const val CHANNEL = "pc-requests"
        const val NOTICE_ID = 3
        private const val TIMEOUT_MS = 30 * 60 * 1000L

        /** The extra that makes [MainActivity] open the Do Not Disturb settings, and nothing else. */
        const val EXTRA_OPEN_SETTINGS = "dev.anyleap.companion.OPEN_DND_SETTINGS"

        fun openDndSettingsIntent(context: Context) =
            Intent(context, MainActivity::class.java)
                .putExtra(EXTRA_OPEN_SETTINGS, true)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
    }
}
