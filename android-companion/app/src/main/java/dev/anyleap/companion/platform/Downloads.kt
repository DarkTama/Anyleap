package dev.anyleap.companion.platform

import android.Manifest
import android.app.DownloadManager
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.ContentUris
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.provider.MediaStore
import android.util.Log
import android.webkit.MimeTypeMap
import androidx.core.app.NotificationCompat
import dev.anyleap.companion.R
import dev.anyleap.companion.data.Entries
import dev.anyleap.companion.data.Tallies
import dev.anyleap.companion.data.downloadMime
import dev.anyleap.companion.data.downloadName
import dev.anyleap.companion.data.noticeId
import dev.anyleap.companion.data.savedNotice
import uniffi.anyleap_proto.FromPc

private const val CHANNEL = "received"

/**
 * Files the PC sends land in the Download folder through the media store, with no storage
 * permission: an entry is pending (invisible) while the bytes come and published when they are all in.
 * Names and types are never logged and never put in a notice.
 */
class Downloads(private val context: Context, private val pcName: (String) -> String?) {
    private class Open(val uri: Uri, val batch: Long, val count: Int, val pcId: String)

    private val resolver get() = context.contentResolver
    private val open = Entries<Open>()
    private val tallies = Tallies()
    private val manager = context.getSystemService(NotificationManager::class.java)
    private val cleaned = Any()
    private var cleanedOnce = false

    init {
        manager.createNotificationChannel(NotificationChannel(CHANNEL, "Files from your PCs", NotificationManager.IMPORTANCE_LOW))
    }

    private val base: Uri get() = MediaStore.Downloads.EXTERNAL_CONTENT_URI

    /** Pending entries this app left when it was killed halfway: deleted once, before any new entry. */
    private fun cleanLeftovers() = synchronized(cleaned) {
        if (cleanedOnce) return@synchronized
        cleanedOnce = true
        var n = 0
        runCatching {
            val cols = arrayOf(MediaStore.MediaColumns._ID)
            val where = "${MediaStore.MediaColumns.IS_PENDING} = 1 AND ${MediaStore.MediaColumns.OWNER_PACKAGE_NAME} = ?"
            val args = arrayOf(context.packageName)
            val cursor = if (Build.VERSION.SDK_INT >= 30) {
                val q = Bundle().apply {
                    putString(android.content.ContentResolver.QUERY_ARG_SQL_SELECTION, where)
                    putStringArray(android.content.ContentResolver.QUERY_ARG_SQL_SELECTION_ARGS, args)
                    putInt(MediaStore.QUERY_ARG_MATCH_PENDING, MediaStore.MATCH_INCLUDE)
                }
                resolver.query(base, cols, q, null)
            } else {
                @Suppress("DEPRECATION")
                resolver.query(MediaStore.setIncludePending(base), cols, where, args, null)
            }
            cursor?.use { c ->
                while (c.moveToNext()) {
                    if (resolver.delete(ContentUris.withAppendedId(base, c.getLong(0)), null, null) > 0) n++
                }
            }
        }
        Log.i("AnyLeapFiles", "leftovers removed=$n")
    }

    /**
     * A descriptor open for writing, detached (Rust owns it), or `null` when the entry could not be made.
     * Not for the main thread.
     */
    fun begin(request: Long, pcId: String, head: FromPc.File): Int? {
        cleanLeftovers()
        val name = downloadName(head.name)
        val mime = downloadMime(head.mime, name) { MimeTypeMap.getSingleton().getMimeTypeFromExtension(it) }
        val values = ContentValues().apply {
            put(MediaStore.MediaColumns.DISPLAY_NAME, name)
            put(MediaStore.MediaColumns.MIME_TYPE, mime)
            put(MediaStore.MediaColumns.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS)
            put(MediaStore.MediaColumns.IS_PENDING, 1)
        }
        // Only the kind of failure is logged, never a name.
        val uri = try {
            resolver.insert(base, values)
        } catch (e: Exception) {
            Log.w("AnyLeapFiles", "begin: insert failed ${e.javaClass.simpleName}")
            null
        } ?: return failedBegin(pcId, head)
        val pfd = try {
            resolver.openFileDescriptor(uri, "w")
        } catch (e: Exception) {
            Log.w("AnyLeapFiles", "begin: open failed ${e.javaClass.simpleName}")
            null
        }
        if (pfd == null) {
            runCatching { resolver.delete(uri, null, null) }
            return failedBegin(pcId, head)
        }
        if (!open.add(request, Open(uri, head.batch.toLong(), head.count.toInt(), pcId))) {
            // The PC gave up while the entry was being made: nothing may stay.
            Log.i("AnyLeapFiles", "begin: request already gone")
            runCatching { pfd.close() }
            runCatching { resolver.delete(uri, null, null) }
            return null
        }
        return pfd.detachFd()
    }

    /** A file whose entry could not be made still counts in its batch, as failed. */
    private fun failedBegin(pcId: String, head: FromPc.File): Int? {
        note(pcId, head.batch.toLong(), head.count.toInt(), false)
        return null
    }

    /** The bytes are in, or the copy ended early. Returns whether the file was published. */
    fun finish(request: Long, complete: Boolean): Boolean {
        val entry = open.end(request) ?: return false
        val published = complete && runCatching {
            resolver.update(entry.uri, ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }, null, null) > 0
        }.getOrDefault(false)
        if (!published) runCatching { resolver.delete(entry.uri, null, null) }
        note(entry.pcId, entry.batch, entry.count, published)
        return published
    }

    /** The request is gone without `finish` (the PC gave up before the bytes): nothing may stay behind. */
    fun abandon(request: Long) {
        val entry = open.markGone(request) ?: return
        runCatching { resolver.delete(entry.uri, null, null) }
        note(entry.pcId, entry.batch, entry.count, false)
    }

    private fun note(pcId: String, batch: Long, count: Int, saved: Boolean) {
        val (done, failed, finished) = tallies.add(pcId, batch, count, saved)
        Log.i("AnyLeapFiles", "file saved=$saved batchDone=$finished")
        if (done == 0 || context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) return
        val view = PendingIntent.getActivity(
            context, 0, Intent(DownloadManager.ACTION_VIEW_DOWNLOADS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val from = pcName(pcId) ?: "your PC"
        manager.notify(
            noticeId(pcId, batch),
            NotificationCompat.Builder(context, CHANNEL)
                .setSmallIcon(R.drawable.ic_pc)
                .setContentTitle("Files from $from")
                .setContentText(savedNotice(done, failed))
                .setContentIntent(view)
                .setAutoCancel(true)
                .setSilent(!finished)
                .setOnlyAlertOnce(true)
                .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
                .build(),
        )
    }
}
