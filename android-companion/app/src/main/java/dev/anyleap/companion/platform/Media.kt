package dev.anyleap.companion.platform

import android.content.ContentResolver
import android.content.ContentUris
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.database.Cursor
import android.graphics.Bitmap
import android.net.Uri
import android.os.Build
import android.os.CancellationSignal
import android.provider.MediaStore
import android.util.Size
import androidx.core.content.edit
import dev.anyleap.companion.data.Choice
import dev.anyleap.companion.data.MediaId
import dev.anyleap.companion.data.MediaPerms
import dev.anyleap.companion.data.imageId
import dev.anyleap.companion.data.listVersion
import dev.anyleap.companion.data.modeOf
import dev.anyleap.companion.data.parseMediaId
import dev.anyleap.companion.data.pickedId
import dev.anyleap.companion.data.readPerms
import dev.anyleap.companion.data.readsImages
import dev.anyleap.companion.data.readsVideos
import dev.anyleap.companion.data.thumbPx
import dev.anyleap.companion.data.videoId
import java.io.ByteArrayOutputStream
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.job
import kotlinx.coroutines.runInterruptible
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext
import uniffi.anyleap_proto.MediaItemWire
import uniffi.anyleap_proto.MediaMode
import uniffi.anyleap_proto.TransferAnswer

/**
 * What the user lets the PCs see of the photos, and what the system lets this app read.
 * The system's part is read again each time and never stored. [tell] reaches the PCs.
 */
class MediaAccess(private val context: Context, private val tell: (MediaMode) -> Unit) {
    private val prefs = context.getSharedPreferences("media", Context.MODE_PRIVATE)
    private val resolver: ContentResolver get() = context.contentResolver
    private val mutableChoice = MutableStateFlow(readChoice())
    private val mutablePicked = MutableStateFlow(readPicked())

    val choice: StateFlow<Choice> = mutableChoice

    /** The uris the user picked, as far as Android still holds a grant for them. */
    val picked: StateFlow<List<Uri>> = mutablePicked

    /** The mode the PCs were last told; `null` until the first time. */
    @Volatile private var told: MediaMode? = null

    private fun readChoice() = runCatching { Choice.valueOf(prefs.getString("choice", null) ?: "Off") }.getOrDefault(Choice.Off)

    private fun readPicked(): List<Uri> {
        val held = persistedHeld()
        return (prefs.getStringSet("picked", emptySet()) ?: emptySet()).sorted().map(Uri::parse).filter { it in held }
    }

    private fun persistedHeld(): Set<Uri> = resolver.persistedUriPermissions.filter { it.isReadPermission }.mapTo(HashSet()) { it.uri }

    fun perms(): MediaPerms = readPerms(Build.VERSION.SDK_INT) { context.checkSelfPermission(it) == PackageManager.PERMISSION_GRANTED }

    fun mode(): MediaMode = modeOf(choice.value, perms())

    /** Reads the stored picks against what Android still holds. Call when the screen comes back. */
    fun refresh() {
        mutablePicked.value = readPicked()
    }

    fun setChoice(c: Choice) {
        prefs.edit { putString("choice", c.name) }
        mutableChoice.value = c
    }

    /**
     * Keeps a grant for each uri. Returns how many could not be kept: a pick Android did not
     * keep a grant for would be unreadable later, so it is not listed.
     */
    fun addPicked(uris: List<Uri>): Int {
        uris.forEach { runCatching { resolver.takePersistableUriPermission(it, Intent.FLAG_GRANT_READ_URI_PERMISSION) } }
        val held = persistedHeld()
        val kept = uris.filter { it in held }
        val all = (mutablePicked.value + kept).distinct()
        prefs.edit { putStringSet("picked", all.mapTo(HashSet()) { it.toString() }) }
        mutablePicked.value = all
        return uris.size - kept.size
    }

    fun removeAll() {
        mutablePicked.value.forEach { runCatching { resolver.releasePersistableUriPermission(it, Intent.FLAG_GRANT_READ_URI_PERMISSION) } }
        prefs.edit { putStringSet("picked", emptySet()) }
        mutablePicked.value = emptyList()
    }

    /**
     * Tells the PCs what they may see: at process start, when the screen is back, after any change
     * of the set, and also when the mode stays the same (the PC then asks for the list again).
     * Not for the main thread.
     */
    fun announce() {
        val mode = mode()
        told = mode
        tell(mode)
    }

    /** Before an answer: the choice or the permissions changed since the PCs were told. */
    fun announceIfChanged(): MediaMode {
        val mode = mode()
        if (mode != told) {
            told = mode
            tell(mode)
        }
        return mode
    }
}

/** What a request about one picture turned into. */
sealed interface Found {
    class Row(val uri: Uri, val mime: String, val video: Boolean) : Found
    class Not(val why: TransferAnswer) : Found
}

/** The answer to one media request. */
sealed interface Served {
    class Listing(val version: String, val items: List<MediaItemWire>) : Served
    object Unchanged : Served
    class Bytes(val bytes: ByteArray, val mime: String) : Served
    /** [fd] is detached: Rust owns it. */
    class Original(val fd: Int, val size: Long?, val mime: String) : Served
    class Not(val why: TransferAnswer) : Served
}

/**
 * Serves the list, thumbnails and originals. Everything is judged against what is allowed when
 * the request runs; an id is never turned into a uri before it was found in that set.
 */
class MediaServer(private val context: Context, private val access: MediaAccess) {
    private val resolver: ContentResolver get() = context.contentResolver
    private val thumbs = Semaphore(4)

    private val imageBase get() = MediaStore.Images.Media.getContentUri(MediaStore.VOLUME_EXTERNAL)
    private val videoBase get() = MediaStore.Video.Media.getContentUri(MediaStore.VOLUME_EXTERNAL)

    private val notPending = "${MediaStore.MediaColumns.IS_PENDING} = 0" +
        if (Build.VERSION.SDK_INT >= 30) " AND ${MediaStore.MediaColumns.IS_TRASHED} = 0" else ""

    fun list(known: String?): Served {
        val mode = access.announceIfChanged()
        if (mode == MediaMode.OFF) return Served.Not(TransferAnswer.NotAllowed)
        val items = if (mode == MediaMode.CHOSEN) pickedItems() else storeItems()
        val version = listVersion(mode, items)
        return if (version == known) Served.Unchanged else Served.Listing(version, items)
    }

    private fun storeItems(): List<MediaItemWire> {
        val perms = access.perms()
        val out = ArrayList<MediaItemWire>()
        if (readsImages(perms)) out += queryStore(imageBase, false)
        if (readsVideos(perms)) out += queryStore(videoBase, true)
        return out.sortedWith(compareByDescending<MediaItemWire> { it.takenMs }.thenBy { it.id })
    }

    private fun queryStore(base: Uri, video: Boolean): List<MediaItemWire> {
        val cols = arrayOf(
            MediaStore.MediaColumns._ID, MediaStore.MediaColumns.DISPLAY_NAME, MediaStore.MediaColumns.BUCKET_DISPLAY_NAME,
            MediaStore.MediaColumns.MIME_TYPE, MediaStore.MediaColumns.DATE_TAKEN, MediaStore.MediaColumns.DATE_MODIFIED,
            MediaStore.MediaColumns.SIZE, MediaStore.MediaColumns.WIDTH, MediaStore.MediaColumns.HEIGHT, MediaStore.MediaColumns.DURATION,
        )
        val out = ArrayList<MediaItemWire>()
        runCatching {
            resolver.query(base, cols, notPending, null, null)?.use { c ->
                while (c.moveToNext()) {
                    val n = c.getLong(0)
                    out += wire(if (video) videoId(n) else imageId(n), video, c, 1, 2, 3, 4, 5, 6, 7, 8, 9, "")
                }
            }
        }
        return out
    }

    private fun pickedItems(): List<MediaItemWire> {
        val cols = arrayOf(
            MediaStore.MediaColumns.DISPLAY_NAME, MediaStore.MediaColumns.MIME_TYPE, MediaStore.MediaColumns.DATE_TAKEN,
            MediaStore.MediaColumns.SIZE, MediaStore.MediaColumns.WIDTH, MediaStore.MediaColumns.HEIGHT, MediaStore.MediaColumns.DURATION,
        )
        val out = ArrayList<MediaItemWire>()
        for (uri in access.picked.value) {
            runCatching {
                resolver.query(uri, cols, null, null, null)?.use { c ->
                    if (!c.moveToFirst()) return@use
                    val mime = c.getStringOrNull(1).orEmpty()
                    // The picker's uris have no modified date: the id changes with the uri, which is enough.
                    out += wire(pickedId(uri.toString()), mime.startsWith("video/"), c, 0, -1, 1, 2, -1, 3, 4, 5, 6, "Chosen")
                }
            }
        }
        return out.sortedWith(compareByDescending<MediaItemWire> { it.takenMs }.thenBy { it.id })
    }

    private fun Cursor.getStringOrNull(i: Int): String? = if (i < 0 || isNull(i)) null else getString(i)

    private fun Cursor.longOr0(i: Int): Long = if (i < 0 || isNull(i)) 0 else runCatching { getLong(i) }.getOrDefault(0).coerceAtLeast(0)

    private fun wire(
        id: String, video: Boolean, c: Cursor,
        name: Int, album: Int, mime: Int, taken: Int, modified: Int, size: Int, w: Int, h: Int, dur: Int, fixedAlbum: String,
    ) = MediaItemWire(
        id = id,
        video = video,
        name = c.getStringOrNull(name).orEmpty(),
        album = c.getStringOrNull(album) ?: fixedAlbum,
        mime = c.getStringOrNull(mime).orEmpty(),
        takenMs = c.longOr0(taken),
        modifiedMs = c.longOr0(modified) * 1000,
        size = c.longOr0(size).toULong(),
        width = c.longOr0(w).coerceAtMost(Int.MAX_VALUE.toLong()).toUInt(),
        height = c.longOr0(h).coerceAtMost(Int.MAX_VALUE.toLong()).toUInt(),
        durationMs = if (video) c.longOr0(dur).toULong() else null,
    )

    /** The picture this id names inside what is allowed now, or why not. */
    fun find(rawId: String): Found {
        val mode = access.announceIfChanged()
        val id = parseMediaId(rawId) ?: return Found.Not(TransferAnswer.NotAllowed)
        if (mode == MediaMode.OFF) return Found.Not(TransferAnswer.NotAllowed)
        if (mode == MediaMode.CHOSEN) {
            val hash = (id as? MediaId.Picked)?.hash ?: return Found.Not(TransferAnswer.NotAllowed)
            val uri = access.picked.value.firstOrNull { pickedId(it.toString()) == "pick:$hash" }
                ?: return Found.Not(TransferAnswer.NotAllowed)
            val mime = runCatching { resolver.getType(uri) }.getOrNull().orEmpty()
            return Found.Row(uri, mime, mime.startsWith("video/"))
        }
        val perms = access.perms()
        val (base, n, video) = when (id) {
            is MediaId.Image -> if (readsImages(perms)) Triple(imageBase, id.n, false) else return Found.Not(TransferAnswer.NotAllowed)
            is MediaId.Video -> if (readsVideos(perms)) Triple(videoBase, id.n, true) else return Found.Not(TransferAnswer.NotAllowed)
            is MediaId.Picked -> return Found.Not(TransferAnswer.NotAllowed)
        }
        // The row must be there, visible and not pending: only then does the id become a uri.
        val found = runCatching {
            resolver.query(
                base, arrayOf(MediaStore.MediaColumns._ID, MediaStore.MediaColumns.MIME_TYPE),
                "${MediaStore.MediaColumns._ID} = ? AND $notPending", arrayOf(n.toString()), null,
            )?.use { c -> if (c.moveToFirst()) c.getStringOrNull(1).orEmpty() else null }
        }.getOrNull() ?: return Found.Not(TransferAnswer.Gone)
        return Found.Row(ContentUris.withAppendedId(base, n), found, video)
    }

    suspend fun thumbnail(rawId: String, maxPx: UInt): Served {
        val row = when (val f = find(rawId)) {
            is Found.Not -> return Served.Not(f.why)
            is Found.Row -> f
        }
        val px = thumbPx(maxPx)
        return thumbs.withPermit {
            withContext(Dispatchers.IO) {
                val signal = CancellationSignal()
                val handle = coroutineContext.job.invokeOnCompletion { if (it is CancellationException) signal.cancel() }
                try {
                    val bmp = runInterruptible { resolver.loadThumbnail(row.uri, Size(px, px), signal) }
                    val out = ByteArrayOutputStream()
                    bmp.compress(Bitmap.CompressFormat.JPEG, 85, out)
                    bmp.recycle()
                    Served.Bytes(out.toByteArray(), "image/jpeg")
                } catch (e: CancellationException) {
                    throw e
                } catch (e: Exception) {
                    Served.Not(TransferAnswer.Failed)
                } finally {
                    handle.dispose()
                }
            }
        }
    }

    /** Opens through the store, so Android takes the location out of the copy. */
    fun original(rawId: String): Served {
        val row = when (val f = find(rawId)) {
            is Found.Not -> return Served.Not(f.why)
            is Found.Row -> f
        }
        val pfd = try {
            resolver.openFileDescriptor(row.uri, "r")
        } catch (e: java.io.FileNotFoundException) {
            null
        } catch (e: SecurityException) {
            return Served.Not(TransferAnswer.NotAllowed)
        } ?: return Served.Not(TransferAnswer.Gone)
        val size = pfd.statSize.takeIf { it >= 0 }
        return Served.Original(pfd.detachFd(), size, row.mime.ifEmpty { "application/octet-stream" })
    }
}
