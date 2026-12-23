package dev.anyleap.companion.data

import uniffi.anyleap_proto.LinkState

/** The most files one share may carry. A longer list sends nothing. */
const val MAX_SHARE_FILES = 100

/** The PC takes at most this much text (UTF-8 bytes). */
const val MAX_SHARE_TEXT_BYTES = 1024 * 1024

/** How long a share to the only connected PC waits, so the user can see where it goes and stop it. */
const val COUNTDOWN_MS = 2000L

/** A uri that is shared by `content://` from another app. `file://` and this app's own provider are refused. */
fun uriAllowed(scheme: String?, authority: String?, ownPackage: String): Boolean {
    // An authority may carry a user id in front: `0@provider`.
    val host = authority?.substringAfterLast('@').orEmpty()
    return scheme == "content" && host.isNotEmpty() && host != ownPackage && !host.startsWith("$ownPackage.")
}

/**
 * The system's media store. With the photos permission this app can open its uris whoever sends
 * them, so a sender must show it may read them itself (see ShareActivity).
 */
fun isMediaUri(authority: String?): Boolean = authority?.substringAfterLast('@') == "media"

private val MEDIA_ID = Regex("[0-9]+|RUID[0-9a-fA-F]{32}")

/**
 * Whether a media uri's path segments name one item: a row of the store or a picker item. Only for
 * these does the store check the sender. Android's `MediaProvider.checkUriPermission` answers
 * "granted" to any app for most other shapes (thumbnails among them), so neither a grant nor the
 * system's answer proves anything there, while this app could open them with its own permission.
 */
fun isMediaRow(segments: List<String>): Boolean {
    if (segments.firstOrNull() in setOf("picker", "picker_get_content", "picker_transcoded")) return true
    if (segments.size < 3 || !MEDIA_ID.matches(segments.last())) return false
    val table = segments.drop(1).dropLast(1)
    return table == listOf("file") || table == listOf("downloads") ||
        (table.size == 2 && table[0] in setOf("images", "video", "audio") && table[1] == "media")
}

/** The store collection a media uri's path is in: `images`, `video`, or `null` for anything else. */
fun mediaCollection(path: String?): String? = path?.split('/')?.firstOrNull { it == "images" || it == "video" }

/**
 * Whether the sender can read a media uri itself: it holds a grant for it (a share from a gallery
 * through the share sheet comes with one), or the photo permission of that collection. The store
 * gives no manifest permission to test, so a sender with only the permission has no grant.
 */
fun callerReadsMedia(granted: Boolean, collection: String?, holdsImages: Boolean, holdsVideos: Boolean): Boolean =
    granted || (collection == "images" && holdsImages) || (collection == "video" && holdsVideos)

/**
 * Whether the intent itself carries a read grant for [uri]. From Android 12 the system refuses to start a
 * screen with a grant the sender cannot give for a uri of the clip (a share through the system share
 * sheet arrives like this, from an app that never says who it is). A uri that only came as an extra is
 * not covered. Only for the media store, and only for the uris [isMediaRow] accepts: the store forces a
 * per-uri check, so the sender is asked even when this app already holds access. For other providers
 * the system may skip that check. On Android 11 and lower any app can grant any media uri, so this
 * proves nothing there: call it only where [mediaProof] asks for a grant (Android 12 and later).
 * [readFlag] is `Intent.FLAG_GRANT_READ_URI_PERMISSION`.
 */
fun grantedByIntent(flags: Int, clipUris: List<String>, uri: String, readFlag: Int = 1): Boolean =
    flags and readFlag != 0 && uri in clipUris

/** What shows that the sender of a media uri may read it. */
enum class MediaProof { None, Grant, GrantOrCaller }

/**
 * Android 12 to 14 check the sender of a read grant but do not name it, so only the grant counts
 * (an ordinary share gets one from the platform). From 15 the caller can be asked too. Android 11
 * and lower prove nothing: the countdown is the guard there.
 */
fun mediaProof(sdk: Int): MediaProof = when {
    callerCheckable(sdk) -> MediaProof.GrantOrCaller
    sdk >= 31 -> MediaProof.Grant
    else -> MediaProof.None
}

/** Whether every one of [uris] has the proof [sdk] asks for. [callerReads] is only called from Android 15. */
fun <T> mediaProven(sdk: Int, uris: List<T>, granted: (T) -> Boolean, callerReads: (T) -> Boolean): Boolean =
    when (mediaProof(sdk)) {
        MediaProof.None -> true
        MediaProof.Grant -> uris.all(granted)
        MediaProof.GrantOrCaller -> uris.all { granted(it) || callerReads(it) }
    }

fun textTooLarge(text: String): Boolean = text.toByteArray().size > MAX_SHARE_TEXT_BYTES

/**
 * The size to announce: the descriptor's own, and only when it is a real file whose size the
 * provider's column does not contradict. A wrong size makes the transfer fail, no size never does.
 */
fun knownSize(statSize: Long, column: Long?): Long? =
    statSize.takeIf { it >= 0 && (column == null || column < 0 || column == it) }

/** Only the last path segment of a name from another app. */
fun cleanName(name: String?): String =
    name.orEmpty().substringAfterLast('/').substringAfterLast('\\').trim().ifEmpty { "file" }

/** "IMG_01.jpg and 2 more, 14.2 MB". */
fun shareSummary(names: List<String>, bytes: Long?): String {
    val first = names.firstOrNull() ?: return ""
    val more = if (names.size > 1) " and ${names.size - 1} more" else ""
    return first + more + (bytes?.let { ", ${sizeText(it)}" } ?: "")
}

fun sizeText(bytes: Long): String = when {
    bytes >= 1_000_000_000 -> "%.1f GB".format(java.util.Locale.US, bytes / 1e9)
    bytes >= 1_000_000 -> "%.1f MB".format(java.util.Locale.US, bytes / 1e6)
    bytes >= 1_000 -> "%.0f kB".format(java.util.Locale.US, bytes / 1e3)
    else -> "$bytes B"
}

/** How a paired PC looks to the share screen and the tile. */
enum class Reach { Ready, TooOld, Offline }

data class ShareablePc(val pcId: String, val name: String, val reach: Reach)

/**
 * `Ready` needs the link to be online and the PC to speak the transfer version
 * (`PhoneLink.canTransfer`); an online older PC is never sent to.
 */
fun reachOf(state: LinkState?, canTransfer: Boolean): Reach = when {
    state !is LinkState.Online -> Reach.Offline
    canTransfer -> Reach.Ready
    else -> Reach.TooOld
}

/** The one connected PC that can take a share, or `null` when there are none or several. */
fun soleReady(pcs: List<ShareablePc>): ShareablePc? = pcs.filter { it.reach == Reach.Ready }.singleOrNull()

/** What the share screen shows for the PCs it has now. */
sealed interface ShareStage {
    /** Descriptors are being opened. */
    data object Preparing : ShareStage

    /** No PC can take it yet; a PC appears here when it connects. */
    data object Waiting : ShareStage

    /** One PC: the send starts after [COUNTDOWN_MS]. */
    data class Counting(val pc: ShareablePc) : ShareStage

    data class Choose(val pcs: List<ShareablePc>) : ShareStage
}

fun stageFor(opening: Boolean, pcs: List<ShareablePc>): ShareStage = when {
    opening -> ShareStage.Preparing
    soleReady(pcs) != null -> ShareStage.Counting(soleReady(pcs)!!)
    pcs.count { it.reach == Reach.Ready } > 1 -> ShareStage.Choose(pcs)
    else -> ShareStage.Waiting
}

/** The tile's second line. */
fun tileSubtitle(pcs: List<ShareablePc>): String = when {
    soleReady(pcs) != null -> soleReady(pcs)!!.name
    pcs.count { it.reach == Reach.Ready } > 1 -> "Choose a PC"
    pcs.any { it.reach == Reach.TooOld } -> "Update AnyLeap on this PC"
    else -> "No PC is connected"
}

/** What the clipboard holds, as far as the tile cares. The text is never shown. */
sealed interface ClipRead {
    data object Empty : ClipRead

    data object TooLarge : ClipRead

    data class Text(val text: String, val sensitive: Boolean) : ClipRead
}

/** Only plain text goes: an image or a file in the clipboard is `Empty` here (they go through Share). */
fun clipRead(isText: Boolean, text: CharSequence?, sensitive: Boolean): ClipRead {
    val body = text?.toString()
    return when {
        !isText || body.isNullOrBlank() -> ClipRead.Empty
        textTooLarge(body) -> ClipRead.TooLarge
        else -> ClipRead.Text(body, sensitive)
    }
}
