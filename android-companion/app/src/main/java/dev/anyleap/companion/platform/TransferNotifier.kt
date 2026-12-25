package dev.anyleap.companion.platform

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import androidx.core.app.NotificationCompat
import dev.anyleap.companion.CompanionApp
import dev.anyleap.companion.R
import dev.anyleap.companion.data.Batch
import dev.anyleap.companion.data.failureText

private const val CHANNEL = "transfers"
private const val BASE_ID = 1000
private const val EXTRA_BATCH = "batch"

/**
 * One progress notice per batch with Cancel; a result notice only when something failed or no
 * screen of the app is open. File names are never put in a notice: it can show on a locked phone.
 */
class TransferNotifier(private val context: Context) {
    private val manager = context.getSystemService(NotificationManager::class.java)
    private var lastProgress = 0L

    init {
        manager.createNotificationChannel(NotificationChannel(CHANNEL, "File transfers", NotificationManager.IMPORTANCE_LOW))
    }

    /**
     * A killed process leaves its "Sending to" notices behind, with a Cancel that reaches nothing:
     * called once when the process starts, before any transfer exists.
     */
    fun clearLeftovers() {
        manager.activeNotifications
            .filter { it.notification.channelId == CHANNEL && it.id in BASE_ID until BASE_ID + 1000 && it.isOngoing }
            .forEach { manager.cancel(it.id) }
    }

    fun show(batch: Batch, visible: Boolean) {
        if (context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) return
        val id = BASE_ID + (batch.id % 1000).toInt()
        if (!batch.finished) {
            if (batch.isText) return
            // Progress arrives four times a second: a notice that often only flickers.
            val now = System.currentTimeMillis()
            if (now - lastProgress < 700) return
            lastProgress = now
            val total = batch.totalBytes
            val builder = NotificationCompat.Builder(context, CHANNEL)
                .setSmallIcon(R.drawable.ic_pc)
                .setContentTitle("Sending to ${batch.pcName}")
                .setContentText("${batch.saved} of ${batch.items.size} sent")
                .setOngoing(true)
                .setOnlyAlertOnce(true)
                .setSilent(true)
                .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
                .addAction(0, "Cancel", cancelIntent(batch.id))
            if (total != null && total > 0) builder.setProgress(100, (batch.doneBytes * 100 / total).toInt().coerceIn(0, 100), false)
            else builder.setProgress(0, 0, true)
            manager.notify(id, builder.build())
            return
        }
        manager.cancel(id)
        val failed = batch.failed.size
        if (failed == 0 && (visible || batch.cancelled)) return
        val text = when {
            failed > 0 && batch.isText -> "The text did not arrive on ${batch.pcName}."
            failed > 0 -> "$failed of ${batch.items.size} ${if (failed == 1) "file was" else "files were"} not sent to ${batch.pcName}."
            batch.isText -> "The text is on ${batch.pcName}."
            else -> "${batch.saved} ${if (batch.saved == 1) "file is" else "files are"} saved on ${batch.pcName}."
        }
        manager.notify(
            id,
            NotificationCompat.Builder(context, CHANNEL)
                .setSmallIcon(R.drawable.ic_pc)
                .setContentTitle(if (failed > 0) "Not everything was sent" else "Sent")
                .setContentText(text)
                .setAutoCancel(true)
                .setSilent(failed == 0)
                .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
                .build(),
        )
    }

    private fun cancelIntent(batch: Long): PendingIntent = PendingIntent.getBroadcast(
        context, batch.toInt(),
        Intent().setComponent(ComponentName(context, TransferCancelReceiver::class.java)).putExtra(EXTRA_BATCH, batch),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )
}

/** Not exported: only the notice's own Cancel button reaches it. */
class TransferCancelReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        // An extra of the wrong type is ignored.
        val batch = runCatching { intent.getLongExtra(EXTRA_BATCH, -1) }.getOrDefault(-1)
        if (batch >= 0) (context.applicationContext as CompanionApp).transfers.cancel(batch)
    }
}
