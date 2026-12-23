package dev.anyleap.companion.ui.share

import android.content.Intent
import android.graphics.Color
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.util.Log
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.collectAsState
import androidx.core.content.IntentCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.anyleap.companion.CompanionApp
import dev.anyleap.companion.data.COUNTDOWN_MS
import dev.anyleap.companion.data.MAX_SHARE_FILES
import dev.anyleap.companion.data.NewItem
import dev.anyleap.companion.data.ShareStage
import dev.anyleap.companion.data.ShareablePc
import dev.anyleap.companion.data.Source
import dev.anyleap.companion.data.shareSummary
import dev.anyleap.companion.data.stageFor
import dev.anyleap.companion.data.isMediaUri
import dev.anyleap.companion.data.textTooLarge
import dev.anyleap.companion.data.uriAllowed
import dev.anyleap.companion.platform.LinkService
import dev.anyleap.companion.platform.openShared
import dev.anyleap.companion.data.callerCheckable
import dev.anyleap.companion.data.grantedByIntent
import dev.anyleap.companion.data.callerReadsMedia
import dev.anyleap.companion.data.mediaCollection
import dev.anyleap.companion.ui.theme.AnyLeapTheme
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** What another app asked to share, after checking. */
private sealed interface Intake {
    data class Files(val uris: List<Uri>) : Intake

    data class Text(val text: String) : Intake

    data class Refused(val title: String, val detail: String) : Intake
}

/**
 * Exported: any app can start it, so it only ever *shows* what it was given. Nothing is sent
 * without a `content://` uri this app can read (a grant given by the sharing app) or, for text,
 * without the user watching the PC's name for [COUNTDOWN_MS] with Cancel in reach. Whatever
 * is wrong with the intent, the result is a message and no transfer, never a crash.
 */
class ShareActivity : ComponentActivity() {
    private val app get() = application as CompanionApp

    private var ui by mutableStateOf<ShareUi>(ShareUi.Preparing)
    private var items: List<NewItem> = emptyList()
    private var text: String? = null
    private var uris: List<Uri> = emptyList()
    private var intentType: String? = null
    private var opening by mutableStateOf(true)
    private var started = false
    private var batchId by mutableStateOf<Long?>(null)

    override fun onCreate(savedInstanceState: Bundle?) {
        val bars = SystemBarStyle.dark(Color.TRANSPARENT)
        enableEdgeToEdge(statusBarStyle = bars, navigationBarStyle = bars)
        super.onCreate(savedInstanceState)
        intentType = runCatching { intent.type }.getOrNull()
        // A screen that comes back from saved state or from Recents never sends: the share is over.
        val old = savedInstanceState != null || (intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0
        val intake = if (old) Intake.Refused("This share is over", "Share again from the other app.") else read(intent)
        when (intake) {
            is Intake.Refused -> {
                opening = false
                ui = ShareUi.Message(intake.title, intake.detail)
            }
            is Intake.Text -> {
                text = intake.text
                opening = false
            }
            is Intake.Files -> {
                uris = intake.uris
                // The service keeps this process alive while files go; the screen may be gone.
                runCatching { LinkService.start(this) }
                openAll()
            }
        }
        setContent { AnyLeapTheme { Content() } }
    }

    /** Whether the app that started this screen can read [uri] itself. From Android 15 (API 35) the caller is known; before, it is not. */
    private fun callerMayRead(uri: Uri): Boolean {
        if (!callerCheckable(Build.VERSION.SDK_INT)) return true
        val clip = runCatching { intent.clipData }.getOrNull()
        val clipUris = (0 until (clip?.itemCount ?: 0)).mapNotNull { clip?.getItemAt(it)?.uri?.toString() }
        if (grantedByIntent(intent.flags, clipUris, uri.toString(), Intent.FLAG_GRANT_READ_URI_PERMISSION)) return true
        val caller = runCatching { initialCaller }.getOrNull() ?: return false
        val granted = runCatching {
            caller.checkContentUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION) == PackageManager.PERMISSION_GRANTED
        }.getOrDefault(false)
        if (granted) return true
        // The store gives a sender with the photo permission no grant: its permission is what counts.
        // By uid: a package lookup is filtered by package visibility and finds nothing here.
        fun holds(permission: String) = checkPermission(permission, android.os.Process.INVALID_PID, caller.uid) == PackageManager.PERMISSION_GRANTED
        val collection = mediaCollection(uri.path)
        val images = holds(android.Manifest.permission.READ_MEDIA_IMAGES)
        val videos = holds(android.Manifest.permission.READ_MEDIA_VIDEO)
        // Numbers only: what the system answers for other process ids, and how many packages of that uid are visible.
        fun raw(pid: Int) = checkPermission(android.Manifest.permission.READ_MEDIA_IMAGES, pid, caller.uid)
        Log.i(
            "AnyLeapShare",
            "caller check: collection=$collection images=$images videos=$videos uid=${caller.uid} me=${android.os.Process.myUid()} " +
                "raw(-1)=${raw(-1)} raw(1)=${raw(1)} raw(2)=${raw(2)} visible=${packageManager.getPackagesForUid(caller.uid)?.size}",
        )
        return callerReadsMedia(granted = false, collection = collection, holdsImages = images, holdsVideos = videos)
    }

    private fun read(intent: Intent): Intake {
        val action = intent.action
        if (action != Intent.ACTION_SEND && action != Intent.ACTION_SEND_MULTIPLE) {
            return Intake.Refused("Nothing to send", "This was not a share.")
        }
        // Extras of the wrong type, or ones that cannot be unpacked, count as no extra.
        val streams = runCatching {
            if (action == Intent.ACTION_SEND) {
                listOfNotNull(IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, Uri::class.java))
            } else {
                IntentCompat.getParcelableArrayListExtra(intent, Intent.EXTRA_STREAM, Uri::class.java).orEmpty()
            }
        }.getOrDefault(emptyList())
        val clip = runCatching { intent.clipData }.getOrNull()
        if ((clip?.itemCount ?: 0) > MAX_SHARE_FILES || streams.size > MAX_SHARE_FILES) {
            return Intake.Refused("Too many files", "At most $MAX_SHARE_FILES files can be sent at once. Nothing was sent.")
        }
        val found = streams.ifEmpty { (0 until (clip?.itemCount ?: 0)).mapNotNull { clip?.getItemAt(it)?.uri } }
        if (found.isNotEmpty()) {
            // `file://` and this app's own files never leave through a share.
            if (found.any { !uriAllowed(it.scheme, it.authority, packageName) }) {
                return Intake.Refused("Nothing was sent", "Only files that another app shares with AnyLeap can be sent.")
            }
            // This app may read media uris itself once the user allowed photos: the sender must be
            // able to read them too, or the share could hand over a picture the sender cannot see.
            if (found.any { isMediaUri(it.authority) && !callerMayRead(it) }) {
                return Intake.Refused("Nothing was sent", "The other app is not allowed to share that picture.")
            }
            return Intake.Files(found)
        }
        val body = runCatching { intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString() }.getOrNull()
        if (body.isNullOrEmpty()) return Intake.Refused("Nothing to send", "There was nothing in this share.")
        if (textTooLarge(body)) return Intake.Refused("That text is too long", "Text over 1 MB cannot be sent. Nothing was sent.")
        return Intake.Text(body)
    }

    /** Opens every uri before anything else happens. Leaving the screen closes what was opened. */
    private fun openAll() {
        lifecycleScope.launch {
            val opened = ArrayList<NewItem>()
            try {
                withContext(Dispatchers.IO) { uris.forEach { opened += openShared(contentResolver, it, intentType) } }
                items = opened
                opening = false
            } finally {
                // Cancelled while a provider was slow: nothing may stay open.
                if (!opening) return@launch
                opened.forEach { it.source?.close() }
            }
        }
    }

    @Composable
    private fun Content() {
        val pcs by remember { pcRows(app) }.collectAsStateWithLifecycle(emptyList())
        val batches by app.transfers.batches.collectAsState()
        val batch = batchId?.let { batches[it] }
        val noneReadable = !opening && uris.isNotEmpty() && items.none { it.source != null }
        val heading = if (text != null) "Send text to" else "Send ${uris.size} ${if (uris.size == 1) "file" else "files"} to"
        val summary = text?.let { "Text" } ?: shareSummary(items.map { it.name }, items.takeIf { l -> l.all { it.size != null } }?.sumOf { it.size!! })
        val stage = stageFor(opening, pcs)
        val shown = when {
            batch != null -> ShareUi.Active(batch, app.transfers.canRetry(batch))
            ui is ShareUi.Message -> ui
            noneReadable -> ShareUi.Active(unreadable(), false)
            stage is ShareStage.Preparing -> ShareUi.Preparing
            else -> ShareUi.Choosing(heading, summary, pcs, stage)
        }
        // The one connected PC gets it after a short wait; a PC that connects later is picked up here.
        val sole = (stage as? ShareStage.Counting)?.pc
        // Counted only while this screen is in front, and from zero after every interruption:
        // another app that covers it must not get its text sent unseen.
        val lifecycle = LocalLifecycleOwner.current.lifecycle
        LaunchedEffect(sole?.pcId, batchId, noneReadable) {
            if (sole != null && batchId == null && !noneReadable && ui !is ShareUi.Message) {
                lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
                    delay(COUNTDOWN_MS)
                    send(sole)
                }
            }
        }
        ShareScreen(
            ui = shown,
            onCancel = ::cancel,
            onChoose = { send(it) },
            onRetry = { batchId?.let(app.transfers::retry) },
            onDone = ::finish,
        )
    }

    private fun unreadable() = dev.anyleap.companion.data.Batch(
        id = -1, pcId = "", pcName = "the PC", isText = false, cancelled = false,
        items = items.mapIndexed { i, it ->
            dev.anyleap.companion.data.Item(i, it.name, it.size, dev.anyleap.companion.data.ItemState.Failed, dev.anyleap.companion.data.Failure.Unreadable)
        },
    )

    /** Hands the files, or the text, to the transfers outside this screen. Once. */
    private fun send(pc: ShareablePc) {
        // A refused intake (too many files, bad extras) has nothing to send: show the refusal only.
        if (started || opening || ui is ShareUi.Message || (text == null && uris.isEmpty())) return
        started = true
        // Handed over: this screen no longer closes the sources, so nothing may cut the hand-over short.
        val files = items
        items = emptyList()
        lifecycleScope.launch {
            withContext(NonCancellable) {
                val reopen: (Int) -> Source? = { i -> openShared(contentResolver, uris[i], intentType).source }
                val id = text?.let { app.transfers.shareText(pc.pcId, pc.name, it, false) }
                    ?: app.transfers.shareFiles(pc.pcId, pc.name, files, reopen)
                batchId = id
                // The screen went away while the hand-over ran: its grant is gone, so release the batch here.
                if (isDestroyed) app.transfers.screenGone(id)
            }
        }
    }

    private fun cancel() {
        val id = batchId
        if (id != null) app.transfers.cancel(id) else finish()
    }

    override fun onDestroy() {
        // Not sent: close what is still open. Sent: the grant ends here, so no retry from now on.
        items.forEach { it.source?.close() }
        batchId?.let(app.transfers::screenGone)
        super.onDestroy()
    }
}
