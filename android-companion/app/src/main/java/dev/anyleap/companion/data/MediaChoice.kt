package dev.anyleap.companion.data

import java.security.MessageDigest
import uniffi.anyleap_proto.MediaItemWire
import uniffi.anyleap_proto.MediaMode

/** What the user let the PCs see of the photos: nothing, what the system allows, or a list they picked. */
enum class Choice { Off, All, Chosen }

/** What the system lets this app read of the media right now. Never stored: read again each time. */
data class MediaPerms(val images: Boolean, val videos: Boolean, val selected: Boolean) {
    val any get() = images || videos || selected
}

private const val READ_EXTERNAL = "android.permission.READ_EXTERNAL_STORAGE"
private const val READ_IMAGES = "android.permission.READ_MEDIA_IMAGES"
private const val READ_VIDEO = "android.permission.READ_MEDIA_VIDEO"
private const val READ_SELECTED = "android.permission.READ_MEDIA_VISUAL_USER_SELECTED"

/** The permissions to ask for when the user picks "All photos and videos" on this Android version. */
fun mediaPermissionNames(sdk: Int): List<String> = when {
    sdk <= 32 -> listOf(READ_EXTERNAL)
    sdk == 33 -> listOf(READ_IMAGES, READ_VIDEO)
    else -> listOf(READ_IMAGES, READ_VIDEO, READ_SELECTED)
}

fun readPerms(sdk: Int, granted: (String) -> Boolean): MediaPerms = when {
    sdk <= 32 -> granted(READ_EXTERNAL).let { MediaPerms(it, it, false) }
    sdk == 33 -> MediaPerms(granted(READ_IMAGES), granted(READ_VIDEO), false)
    else -> MediaPerms(granted(READ_IMAGES), granted(READ_VIDEO), granted(READ_SELECTED))
}

/**
 * What the PCs are told. "All" with only some of the access (one kind, or the system's own
 * selection) is `Limited`; with none it is `Off`. "Only ones I choose" never needs a permission.
 */
fun modeOf(choice: Choice, perms: MediaPerms): MediaMode = when (choice) {
    Choice.Off -> MediaMode.OFF
    Choice.Chosen -> MediaMode.CHOSEN
    Choice.All -> when {
        perms.images && perms.videos -> MediaMode.ALL
        perms.any -> MediaMode.LIMITED
        else -> MediaMode.OFF
    }
}

/** The user wants all photos but the system gives nothing: the screen says why. */
fun allIsBlocked(choice: Choice, perms: MediaPerms) = choice == Choice.All && !perms.any

/** Whether the store is read for pictures and for videos. With the system's selection both are asked; it filters. */
fun readsImages(perms: MediaPerms) = perms.images || perms.selected

fun readsVideos(perms: MediaPerms) = perms.videos || perms.selected

/** An id from the PC. It names a row of the store or a picked uri, never a path. */
sealed interface MediaId {
    data class Image(val n: Long) : MediaId
    data class Video(val n: Long) : MediaId
    data class Picked(val hash: String) : MediaId
}

private val STORE_ID = Regex("^(img|vid):(0|[1-9][0-9]{0,17})$")
private val PICK_ID = Regex("^pick:[0-9a-f]{16}$")

/** Strict: anything that is not exactly one of the three shapes is `null`. */
fun parseMediaId(id: String): MediaId? {
    STORE_ID.matchEntire(id)?.let { m ->
        val n = m.groupValues[2].toLong()
        return if (m.groupValues[1] == "img") MediaId.Image(n) else MediaId.Video(n)
    }
    return if (PICK_ID.matches(id)) MediaId.Picked(id.removePrefix("pick:")) else null
}

fun imageId(n: Long) = "img:$n"

fun videoId(n: Long) = "vid:$n"

/** A picked uri keeps its id for as long as the uri stays the same, whatever the list looks like. */
fun pickedId(uri: String): String = "pick:" + sha256(uri.toByteArray()).take(8).joinToString("") { "%02x".format(it) }

private fun sha256(b: ByteArray) = MessageDigest.getInstance("SHA-256").digest(b)

/** Changes whenever something the PC would show changes: the same for every Android version. */
fun listVersion(mode: MediaMode, items: List<MediaItemWire>): String {
    val d = MessageDigest.getInstance("SHA-256")
    d.update(mode.name.toByteArray())
    for (i in items) {
        d.update(0)
        d.update(i.id.toByteArray())
        // Name and album too: a renamed or moved picture must not stay stale on the PC.
        d.update(0)
        d.update(i.name.toByteArray())
        d.update(0)
        d.update(i.album.toByteArray())
        d.update(longBytes(i.takenMs))
        d.update(longBytes(i.modifiedMs))
        d.update(longBytes(i.size.toLong()))
    }
    return d.digest().take(16).joinToString("") { "%02x".format(it) }
}

private fun longBytes(v: Long) = ByteArray(8) { (v shr (8 * it)).toByte() }

fun thumbPx(px: UInt): Int = px.coerceIn(64u, 1024u).toInt()

fun iconPx(px: UInt): Int = px.coerceIn(32u, 256u).toInt()

private const val MAX_NAME_BYTES = 200

/**
 * The name a file from the PC gets: the last path segment, no control characters, at most
 * [MAX_NAME_BYTES] UTF-8 bytes with the extension kept; nothing left becomes "file".
 */
fun downloadName(raw: String): String {
    val last = raw.substringAfterLast('/').substringAfterLast('\\')
    val clean = last.filter { it.code >= 0x20 && it.code != 0x7f }.trim()
    if (clean.isEmpty() || clean.all { it == '.' }) return "file"
    if (clean.toByteArray().size <= MAX_NAME_BYTES) return clean
    val dot = clean.lastIndexOf('.')
    val ext = if (dot > 0 && clean.length - dot <= 20) clean.substring(dot) else ""
    val room = MAX_NAME_BYTES - ext.toByteArray().size
    var base = clean.removeSuffix(ext)
    while (base.isNotEmpty() && base.toByteArray().size > room) base = base.dropLast(1)
    // Dropping one char may leave half a surrogate pair.
    if (base.isNotEmpty() && base.last().isHighSurrogate()) base = base.dropLast(1)
    return base.ifEmpty { "file" } + ext
}

/** The type from the PC's head, else from the extension, else a plain byte stream. */
fun downloadMime(head: String, name: String, byExtension: (String) -> String?): String =
    head.trim().takeIf { it.contains('/') && !it.startsWith("/") && !it.endsWith("/") }
        ?: name.substringAfterLast('.', "").lowercase().takeIf { it.isNotEmpty() }?.let(byExtension)
        ?: "application/octet-stream"

fun savedNotice(saved: Int, failed: Int): String = buildString {
    append("$saved ${if (saved == 1) "file is" else "files are"} saved in Download")
    if (failed > 0) append(". $failed did not arrive")
    append('.')
}

/** The one line under "Photos" on Home. */
fun photosSummary(choice: Choice, mode: MediaMode, picked: Int): String = when {
    choice == Choice.Off -> "Off. Your PCs cannot see any."
    choice == Choice.Chosen -> if (picked == 0) "Only ones you choose. None yet." else "Only ones you choose: $picked"
    mode == MediaMode.ALL -> "All photos and videos"
    mode == MediaMode.LIMITED -> "Limited by Android to what you allowed"
    else -> "Needs access. Open to allow it."
}
