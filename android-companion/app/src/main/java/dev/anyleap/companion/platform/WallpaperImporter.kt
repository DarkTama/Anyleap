package dev.anyleap.companion.platform

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.ImageDecoder
import android.graphics.Paint
import android.graphics.Rect
import android.net.Uri
import android.os.Build
import android.system.ErrnoException
import android.system.OsConstants
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import dev.anyleap.companion.data.MAX_WALLPAPER_CACHE_BYTES
import dev.anyleap.companion.data.MAX_WALLPAPER_SOURCE_BYTES
import dev.anyleap.companion.data.MAX_WALLPAPER_SOURCE_PIXELS
import dev.anyleap.companion.data.MAX_WALLPAPER_SOURCE_SIDE
import dev.anyleap.companion.data.SizedWallpaperCache
import dev.anyleap.companion.data.WALLPAPER_BACKDROP_ARGB
import dev.anyleap.companion.data.WallpaperCacheKey
import dev.anyleap.companion.data.WallpaperImportResult
import dev.anyleap.companion.data.WallpaperStore
import dev.anyleap.companion.data.bitmapBytes
import dev.anyleap.companion.data.centerCropRect
import dev.anyleap.companion.data.displayDecodeTarget
import dev.anyleap.companion.data.isOutOfSpaceError
import dev.anyleap.companion.data.savedRevision
import dev.anyleap.companion.data.shouldFlattenBitmap
import dev.anyleap.companion.data.wallpaperScaleTarget
import java.io.FileNotFoundException
import java.io.IOException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/**
 * Decodes a picked picture upright, scales the long side to at most 2560 px, flattens alpha/HDR
 * gainmaps onto Ink 950, and re-encodes as a fresh JPEG so location and camera metadata are gone.
 * Animated images are decoded as a single static frame. Nothing about the picture is logged.
 */
class WallpaperImporter(
    private val context: Context,
    private val store: WallpaperStore,
    private val cache: WallpaperBitmapCache? = null,
) {
    private val importMutex = Mutex()

    suspend fun importFromUri(uri: Uri?): WallpaperImportResult {
        if (uri == null) return WallpaperImportResult.NoSource
        return importMutex.withLock {
            withContext(Dispatchers.IO) {
                val declaredBytes = readDeclaredSize(uri)
                if (declaredBytes != null && declaredBytes > MAX_WALLPAPER_SOURCE_BYTES) {
                    return@withContext WallpaperImportResult.TooLarge
                }
                val result = store.replaceFrom(
                    declaredBytes = declaredBytes,
                    isOutOfSpace = ::isAndroidOutOfSpace,
                ) { out ->
                    decodeAndEncode(uri, out)
                }
                result.savedRevision?.let { rev ->
                    cache?.evictOtherRevisions(rev)
                }
                result
            }
        }
    }

    private fun readDeclaredSize(uri: Uri): Long? = try {
        context.contentResolver.openAssetFileDescriptor(uri, "r")?.use { afd ->
            afd.length.takeIf { it >= 0L }
        }
    } catch (_: IOException) {
        null
    } catch (_: SecurityException) {
        null
    }

    private fun decodeAndEncode(uri: Uri, out: java.io.OutputStream): WallpaperImportResult? {
        var rejected: WallpaperImportResult? = null
        var decoded: Bitmap? = null
        var toEncode: Bitmap? = null
        return try {
            val source = ImageDecoder.createSource(context.contentResolver, uri)
            decoded = ImageDecoder.decodeBitmap(source) { decoder, info, _ ->
                val w = info.size.width
                val h = info.size.height
                if (w <= 0 || h <= 0) {
                    rejected = WallpaperImportResult.InvalidImage
                    throw DecodeAbort()
                }
                if (w > MAX_WALLPAPER_SOURCE_SIDE ||
                    h > MAX_WALLPAPER_SOURCE_SIDE ||
                    w.toLong() * h.toLong() > MAX_WALLPAPER_SOURCE_PIXELS
                ) {
                    rejected = WallpaperImportResult.TooLarge
                    throw DecodeAbort()
                }
                val target = wallpaperScaleTarget(w, h)
                if (target == null) {
                    rejected = WallpaperImportResult.TooLarge
                    throw DecodeAbort()
                }
                // ImageDecoder applies EXIF orientation automatically and returns a single static
                // frame for animated formats. Software allocation is required for re-encoding.
                decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
                decoder.setTargetSize(target.width, target.height)
                decoder.setOnPartialImageListener { false }
            }
            val src = decoded ?: return WallpaperImportResult.InvalidImage
            val hasGainmap = if (Build.VERSION.SDK_INT >= 34) src.hasGainmap() else false
            val bitmap = if (shouldFlattenBitmap(src.hasAlpha(), hasGainmap)) {
                val flat = Bitmap.createBitmap(src.width, src.height, Bitmap.Config.ARGB_8888)
                val canvas = Canvas(flat)
                canvas.drawColor(WALLPAPER_BACKDROP_ARGB)
                canvas.drawBitmap(src, 0f, 0f, null)
                src.recycle()
                decoded = null
                flat
            } else {
                src
            }
            toEncode = bitmap
            // Preserve the real IOException (e.g. ENOSPC) if Bitmap.compress swallows it.
            var writeError: IOException? = null
            val tracked = object : java.io.OutputStream() {
                override fun write(b: Int) = try {
                    out.write(b)
                } catch (e: IOException) {
                    writeError = e
                    throw e
                }

                override fun write(b: ByteArray, off: Int, len: Int) = try {
                    out.write(b, off, len)
                } catch (e: IOException) {
                    writeError = e
                    throw e
                }

                override fun flush() = try {
                    out.flush()
                } catch (e: IOException) {
                    writeError = e
                    throw e
                }
            }
            val ok = bitmap.compress(Bitmap.CompressFormat.JPEG, 90, tracked)
            val err = writeError
            if (err != null) throw err
            if (!ok) WallpaperImportResult.Failed else null
        } catch (_: DecodeAbort) {
            rejected ?: WallpaperImportResult.InvalidImage
        } catch (_: ImageDecoder.DecodeException) {
            rejected ?: WallpaperImportResult.InvalidImage
        } catch (_: FileNotFoundException) {
            WallpaperImportResult.InvalidImage
        } catch (_: SecurityException) {
            WallpaperImportResult.InvalidImage
        } catch (_: OutOfMemoryError) {
            WallpaperImportResult.TooLarge
        } catch (e: IOException) {
            if (isAndroidOutOfSpace(e)) WallpaperImportResult.NoSpace else WallpaperImportResult.Failed
        } finally {
            if (toEncode != null && toEncode !== decoded && !toEncode.isRecycled) {
                toEncode.recycle()
            }
            if (decoded != null && !decoded.isRecycled) {
                decoded.recycle()
            }
        }
    }

    private class DecodeAbort : RuntimeException()
}

private fun isAndroidOutOfSpace(error: Throwable): Boolean =
    isOutOfSpaceError(error) { it is ErrnoException && it.errno == OsConstants.ENOSPC }

/**
 * Decoded wallpaper image plus a tiny 16×16 pixel sample from the visible center crop for
 * deciding whether home app names need a shade behind them.
 */
data class DecodedWallpaper(
    val key: WallpaperCacheKey,
    val bitmap: ImageBitmap,
    val samplePixels: IntArray,
)

/**
 * Shared byte-bounded LRU cache of decoded AnyFlex wallpapers, keyed by
 * `(revision, decodedWidth, decodedHeight)`. Two Flex displays of the same stepped size share one
 * decoded bitmap; entries bound to active holders are never evicted, and unused entries are
 * dropped when the last holder unbinds.
 */
class WallpaperBitmapCache(
    private val store: WallpaperStore,
    maxBytes: Long = MAX_WALLPAPER_CACHE_BYTES,
) {
    private val cache = SizedWallpaperCache<DecodedWallpaper>(maxBytes)
    private val mutex = Mutex()

    suspend fun load(revision: Long, viewWidth: Int, viewHeight: Int): DecodedWallpaper? {
        val current = store.state.value
        if (!current.hasWallpaper || current.revision != revision) return null
        return withContext(Dispatchers.IO) {
            val file = store.imageFile
            if (!file.exists() || file.length() <= 0L) return@withContext null
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeFile(file.absolutePath, bounds)
            val target = displayDecodeTarget(bounds.outWidth, bounds.outHeight, viewWidth, viewHeight)
                ?: return@withContext null
            val key = WallpaperCacheKey(revision, target.width, target.height)
            cache.get(key)?.let { return@withContext it }

            mutex.withLock {
                val fresh = store.state.value
                if (!fresh.hasWallpaper || fresh.revision != revision) return@withLock null
                cache.evictOtherRevisions(revision)
                cache.get(key)?.let { return@withLock it }
                val decoded = decodeForSize(file, target.width, target.height) ?: return@withLock null
                val sample = sampleVisibleCrop(decoded, viewWidth, viewHeight)
                val bytes = decoded.byteCount.toLong().coerceAtLeast(bitmapBytes(decoded.width, decoded.height))
                val entry = DecodedWallpaper(key, decoded.asImageBitmap(), sample)
                // Guard against a reset/replace that raced with decoding.
                val after = store.state.value
                if (!after.hasWallpaper || after.revision != revision) {
                    return@withLock null
                }
                cache.put(key, entry, bytes)
                entry
            }
        }
    }

    fun bind(holder: Any, key: WallpaperCacheKey) {
        cache.bind(holder, key)
    }

    fun unbind(holder: Any) {
        cache.unbind(holder)
    }

    fun evictOtherRevisions(revision: Long) {
        cache.evictOtherRevisions(revision)
    }

    fun clear() {
        cache.clear()
    }

    private fun decodeForSize(file: java.io.File, targetW: Int, targetH: Int): Bitmap? = try {
        val source = ImageDecoder.createSource(file)
        ImageDecoder.decodeBitmap(source) { decoder, _, _ ->
            decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
            decoder.setTargetSize(targetW, targetH)
        }
    } catch (_: ImageDecoder.DecodeException) {
        null
    } catch (_: IOException) {
        null
    } catch (_: OutOfMemoryError) {
        null
    }

    private fun sampleVisibleCrop(bitmap: Bitmap, viewWidth: Int, viewHeight: Int): IntArray {
        val crop = centerCropRect(bitmap.width, bitmap.height, viewWidth, viewHeight)
        if (crop.width <= 0 || crop.height <= 0) return IntArray(0)
        val side = 16
        val sample = Bitmap.createBitmap(side, side, Bitmap.Config.ARGB_8888)
        return try {
            val canvas = Canvas(sample)
            val src = Rect(crop.left, crop.top, crop.left + crop.width, crop.top + crop.height)
            val dst = Rect(0, 0, side, side)
            val paint = Paint(Paint.FILTER_BITMAP_FLAG)
            canvas.drawBitmap(bitmap, src, dst, paint)
            IntArray(side * side).also { pixels ->
                sample.getPixels(pixels, 0, side, 0, 0, side, side)
            }
        } finally {
            sample.recycle()
        }
    }
}
