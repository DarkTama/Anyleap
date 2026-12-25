package dev.anyleap.companion.platform

import android.content.ContentResolver
import android.net.Uri
import android.provider.OpenableColumns
import dev.anyleap.companion.data.NewItem
import dev.anyleap.companion.data.cleanName
import dev.anyleap.companion.data.knownSize

/**
 * Opens one shared uri for reading. Blocks while the other app's provider answers: never call it
 * on the main thread. A uri without a grant, or any provider failure, gives an item without a
 * source, which is then listed as not sent. Names and sizes are never logged.
 */
fun openShared(resolver: ContentResolver, uri: Uri, intentType: String?): NewItem {
    var name: String? = null
    var column: Long? = null
    runCatching {
        resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { c ->
            if (c.moveToFirst()) {
                c.getColumnIndex(OpenableColumns.DISPLAY_NAME).takeIf { it >= 0 }?.let { name = c.getString(it) }
                c.getColumnIndex(OpenableColumns.SIZE).takeIf { it >= 0 && !c.isNull(it) }?.let { column = c.getLong(it) }
            }
        }
    }
    val mime = runCatching { resolver.getType(uri) }.getOrNull()
        ?: intentType?.takeIf { it != "*/*" }
        ?: "application/octet-stream"
    val pfd = try {
        resolver.openFileDescriptor(uri, "r")
    } catch (e: Exception) {
        null
    }
    return NewItem(
        name = cleanName(name ?: uri.lastPathSegment),
        size = pfd?.let { knownSize(it.statSize, column) },
        mime = mime,
        source = pfd?.let(::PfdSource),
    )
}
