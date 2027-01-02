package dev.anyleap.companion.data

import java.io.File
import java.io.IOException
import java.io.OutputStream
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import org.json.JSONException
import org.json.JSONObject

/**
 * Private AnyFlex wallpaper copy (`flex-wallpaper.jpg`) and its settings (`flex-wallpaper.json`).
 * Shared by all AnyFlex activity instances and Settings through [CompanionApp].
 * Stays on this phone, excluded from backups, never sent to a PC, never logged.
 */
class WallpaperStore(
    val imageFile: File,
    private val prefsFile: File,
    private val moveFile: (File, File) -> Unit = ::moveAtomically,
) {
    private class Prefs(val dimPercent: Int, val revision: Long)

    private val mutableState: MutableStateFlow<WallpaperState>

    val state: StateFlow<WallpaperState> get() = mutableState

    init {
        cleanupWallpaperTempFiles(imageFile, prefsFile)
        val hasImage = hasValidImage()
        val prefs = readPrefs(hasImage)
        mutableState = MutableStateFlow(
            WallpaperState(
                hasWallpaper = hasImage,
                dimPercent = prefs.dimPercent,
                revision = prefs.revision,
            ),
        )
    }

    /**
     * Atomically replaces the stored wallpaper copy with bytes written by [encode].
     * [encode] returns null on success, or a [WallpaperImportResult] describing why decoding failed.
     * Any failure before the final atomic rename leaves the previous wallpaper and prefs untouched.
     */
    @Synchronized
    fun replaceFrom(
        declaredBytes: Long?,
        isOutOfSpace: (Throwable) -> Boolean = { isOutOfSpaceError(it) },
        encode: (OutputStream) -> WallpaperImportResult?,
    ): WallpaperImportResult {
        if (declaredBytes != null && declaredBytes > MAX_WALLPAPER_SOURCE_BYTES) {
            return WallpaperImportResult.TooLarge
        }
        val current = mutableState.value
        val nextRevision = current.revision + 1L
        val imgTemp = tempFileFor(imageFile)
        val prefsTemp = tempFileFor(prefsFile)
        var failure: WallpaperImportResult? = null
        var imageReplaced = false
        return try {
            imageFile.parentFile?.mkdirs()
            imgTemp.outputStream().use { out ->
                failure = encode(out)
                if (failure != null) return@use
                out.flush()
                out.fd.sync()
            }
            val fail = failure
            if (fail != null) {
                imgTemp.delete()
                return fail
            }
            if (!imgTemp.exists() || imgTemp.length() <= 0L) {
                imgTemp.delete()
                return WallpaperImportResult.InvalidImage
            }
            writeSyncedTemp(prefsFile) { out ->
                out.write(encodePrefs(current.dimPercent, nextRevision))
            }
            moveFile(imgTemp, imageFile)
            imageReplaced = true
            moveFile(prefsTemp, prefsFile)
            mutableState.value = current.copy(hasWallpaper = true, revision = nextRevision)
            WallpaperImportResult.Saved(nextRevision)
        } catch (e: IOException) {
            imgTemp.delete()
            prefsTemp.delete()
            if (imageReplaced) {
                // The new picture is already on disk: advance state so caches drop the old one.
                mutableState.value = current.copy(hasWallpaper = true, revision = nextRevision)
                WallpaperImportResult.SavedWithoutPrefs(nextRevision)
            } else if (isOutOfSpace(e)) {
                WallpaperImportResult.NoSpace
            } else {
                WallpaperImportResult.Failed
            }
        } catch (e: OutOfMemoryError) {
            imgTemp.delete()
            prefsTemp.delete()
            if (imageReplaced) {
                mutableState.value = current.copy(hasWallpaper = true, revision = nextRevision)
                WallpaperImportResult.SavedWithoutPrefs(nextRevision)
            } else {
                WallpaperImportResult.TooLarge
            }
        } catch (e: Throwable) {
            imgTemp.delete()
            prefsTemp.delete()
            if (imageReplaced) {
                mutableState.value = current.copy(hasWallpaper = true, revision = nextRevision)
            }
            throw e
        }
    }

    /** Clamps [percent] to 0..70 and saves it without bumping the image revision. */
    @Synchronized
    fun setDim(percent: Int): Boolean {
        val clamped = clampDimPercent(percent)
        val current = mutableState.value
        if (current.dimPercent == clamped && prefsFile.exists()) return true
        return try {
            val temp = writeSyncedTemp(prefsFile) { out ->
                out.write(encodePrefs(clamped, current.revision))
            }
            moveFile(temp, prefsFile)
            mutableState.value = current.copy(dimPercent = clamped)
            true
        } catch (_: IOException) {
            tempFileFor(prefsFile).delete()
            false
        }
    }

    /** Deletes the saved copy, resets dim to 35%, and bumps the revision so caches drop it. */
    @Synchronized
    fun reset(): Boolean {
        val current = mutableState.value
        val nextRevision = current.revision + 1L
        return try {
            cleanupWallpaperTempFiles(imageFile, prefsFile)
            if (imageFile.exists() && !imageFile.delete()) {
                return false
            }
            val temp = writeSyncedTemp(prefsFile) { out ->
                out.write(encodePrefs(DEFAULT_WALLPAPER_DIM, nextRevision))
            }
            moveFile(temp, prefsFile)
            mutableState.value = WallpaperState(
                hasWallpaper = false,
                dimPercent = DEFAULT_WALLPAPER_DIM,
                revision = nextRevision,
            )
            true
        } catch (_: IOException) {
            tempFileFor(prefsFile).delete()
            false
        }
    }

    private fun hasValidImage(): Boolean = try {
        imageFile.exists() && imageFile.isFile && imageFile.length() > 0L
    } catch (_: IOException) {
        false
    }

    private fun encodePrefs(dimPercent: Int, revision: Long): ByteArray =
        JSONObject()
            .put("dim", clampDimPercent(dimPercent))
            .put("revision", revision)
            .toString()
            .toByteArray()

    private fun readPrefs(hasImage: Boolean): Prefs {
        val fallbackRev = if (hasImage) 1L else 0L
        if (!prefsFile.exists()) return Prefs(DEFAULT_WALLPAPER_DIM, fallbackRev)
        return try {
            val json = JSONObject(prefsFile.readText())
            val dim = if (json.has("dim") && !json.isNull("dim")) {
                clampDimPercent(json.getInt("dim"))
            } else {
                DEFAULT_WALLPAPER_DIM
            }
            val rev = if (json.has("revision") && !json.isNull("revision")) {
                json.getLong("revision").coerceAtLeast(fallbackRev)
            } else {
                fallbackRev
            }
            Prefs(dim, rev)
        } catch (_: JSONException) {
            Prefs(DEFAULT_WALLPAPER_DIM, fallbackRev)
        } catch (_: IOException) {
            Prefs(DEFAULT_WALLPAPER_DIM, fallbackRev)
        }
    }
}
