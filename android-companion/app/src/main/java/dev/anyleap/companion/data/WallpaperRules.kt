package dev.anyleap.companion.data

import java.io.File
import java.io.OutputStream
import java.nio.file.Files
import java.nio.file.StandardCopyOption.ATOMIC_MOVE
import java.nio.file.StandardCopyOption.REPLACE_EXISTING
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow
import kotlin.math.roundToInt

/** Maximum long side kept in the Companion's private wallpaper copy. */
const val MAX_WALLPAPER_LONG_SIDE = 2560

/** Dim overlay range in percent (0–70%), starting at 35%. */
const val MIN_WALLPAPER_DIM = 0
const val MAX_WALLPAPER_DIM = 70
const val DEFAULT_WALLPAPER_DIM = 35

/** Maximum decoded bitmap cache budget (64 MiB), always keeping at least what is in use. */
const val MAX_WALLPAPER_CACHE_BYTES = 64L * 1024L * 1024L

/** Decode sizes are rounded up in steps so small window resizes share one cached bitmap. */
const val WALLPAPER_DECODE_STEP_PX = 128

/** Delay before decoding a new size when a wallpaper of the same revision is already shown. */
const val WALLPAPER_RESIZE_DEBOUNCE_MS = 250L

/** Error shown when saving the dim slider value fails. */
const val DIM_SAVE_ERROR = "Could not save the dim setting."

/** Rejects absurdly large source files and dimension bombs before full decode. */
const val MAX_WALLPAPER_SOURCE_BYTES = 50L * 1024L * 1024L
const val MAX_WALLPAPER_SOURCE_SIDE = 32_768
const val MAX_WALLPAPER_SOURCE_PIXELS = 250_000_000L

/** Dark backdrop color matching InkGold.INK_950 for flattening transparent images. */
const val WALLPAPER_BACKDROP_ARGB = 0xFF12141F.toInt()

/** Alpha for the dark shade behind home app names on bright pictures (WCAG AA >= 4.5 on white). */
const val WALLPAPER_LABEL_SHADE_ALPHA = 0.78f

/** Shown when the system photo picker cannot open on the Flex virtual display. */
const val PICK_ON_PHONE_MESSAGE = "Pick the wallpaper in AnyLeap Settings on your phone."

/** Minimum WCAG contrast ratio targeted for InkGold.TEXT (#C9CBD6) against the dimmed wallpaper. */
private const val MIN_READABLE_CONTRAST = 4.5f
private const val TEXT_LUMINANCE_ARGB = 0xFFC9CBD6.toInt()

data class PixelSize(val width: Int, val height: Int)

data class CropRect(val left: Int, val top: Int, val width: Int, val height: Int)

data class WallpaperState(
    val hasWallpaper: Boolean = false,
    val dimPercent: Int = DEFAULT_WALLPAPER_DIM,
    val revision: Long = 0L,
)

sealed interface WallpaperImportResult {
    data class Saved(val revision: Long) : WallpaperImportResult
    data class SavedWithoutPrefs(val revision: Long) : WallpaperImportResult
    data object NoSource : WallpaperImportResult
    data object InvalidImage : WallpaperImportResult
    data object TooLarge : WallpaperImportResult
    data object NoSpace : WallpaperImportResult
    data object Failed : WallpaperImportResult
}

val WallpaperImportResult.savedRevision: Long?
    get() = when (this) {
        is WallpaperImportResult.Saved -> revision
        is WallpaperImportResult.SavedWithoutPrefs -> revision
        else -> null
    }

fun clampDimPercent(percent: Int): Int = percent.coerceIn(MIN_WALLPAPER_DIM, MAX_WALLPAPER_DIM)

fun wallpaperSummary(state: WallpaperState): String =
    if (state.hasWallpaper) "Custom picture \u00B7 ${clampDimPercent(state.dimPercent)}% dim" else "Default look"

fun wallpaperErrorText(result: WallpaperImportResult): String? = when (result) {
    is WallpaperImportResult.Saved, WallpaperImportResult.NoSource -> null
    is WallpaperImportResult.SavedWithoutPrefs -> "The new picture was saved, but its settings could not be updated."
    WallpaperImportResult.InvalidImage -> "Could not read that picture. Try another one."
    WallpaperImportResult.TooLarge -> "That picture is too large to use as a wallpaper."
    WallpaperImportResult.NoSpace -> "Not enough storage to save the picture. The previous wallpaper was kept."
    WallpaperImportResult.Failed -> "Could not save that picture. The previous wallpaper was kept."
}

/**
 * Computes the target size for storing a picked picture, preserving aspect ratio and capping the
 * long side at [maxLongSide]. Returns null for zero, negative, or implausibly large dimensions.
 */
fun wallpaperScaleTarget(
    srcWidth: Int,
    srcHeight: Int,
    maxLongSide: Int = MAX_WALLPAPER_LONG_SIDE,
): PixelSize? {
    if (srcWidth <= 0 || srcHeight <= 0 || maxLongSide <= 0) return null
    if (srcWidth > MAX_WALLPAPER_SOURCE_SIDE || srcHeight > MAX_WALLPAPER_SOURCE_SIDE) return null
    if (srcWidth.toLong() * srcHeight.toLong() > MAX_WALLPAPER_SOURCE_PIXELS) return null
    val longSide = max(srcWidth, srcHeight)
    if (longSide <= maxLongSide) return PixelSize(srcWidth, srcHeight)
    val scale = maxLongSide.toDouble() / longSide.toDouble()
    val targetW = (srcWidth * scale).roundToInt().coerceIn(1, maxLongSide)
    val targetH = (srcHeight * scale).roundToInt().coerceIn(1, maxLongSide)
    return PixelSize(targetW, targetH)
}

/**
 * Computes a decode size that fills [viewWidth] x [viewHeight] with center-crop, rounded up to
 * [stepPx] so nearly equal window sizes share one cached bitmap. Never smaller than needed,
 * never larger than the stored picture, and never exceeding [maxLongSide].
 */
fun displayDecodeTarget(
    imageWidth: Int,
    imageHeight: Int,
    viewWidth: Int,
    viewHeight: Int,
    maxLongSide: Int = MAX_WALLPAPER_LONG_SIDE,
    stepPx: Int = WALLPAPER_DECODE_STEP_PX,
): PixelSize? {
    val base = wallpaperScaleTarget(imageWidth, imageHeight, maxLongSide) ?: return null
    if (viewWidth <= 0 || viewHeight <= 0) return base
    val coverScale = max(
        viewWidth.toDouble() / base.width.toDouble(),
        viewHeight.toDouble() / base.height.toDouble(),
    )
    if (coverScale >= 1.0) return base
    val step = stepPx.coerceAtLeast(1)
    val rawW = kotlin.math.ceil(base.width * coverScale).toInt().coerceIn(1, base.width)
    val rawH = kotlin.math.ceil(base.height * coverScale).toInt().coerceIn(1, base.height)
    val targetW: Int
    val targetH: Int
    if (base.width >= base.height) {
        targetW = roundUpToStep(rawW, step).coerceIn(rawW, base.width)
        val scale = targetW.toDouble() / base.width.toDouble()
        targetH = kotlin.math.ceil(base.height * scale).toInt().coerceIn(rawH, base.height)
    } else {
        targetH = roundUpToStep(rawH, step).coerceIn(rawH, base.height)
        val scale = targetH.toDouble() / base.height.toDouble()
        targetW = kotlin.math.ceil(base.width * scale).toInt().coerceIn(rawW, base.width)
    }
    return PixelSize(targetW, targetH)
}

private fun roundUpToStep(value: Int, step: Int): Int {
    if (step <= 1 || value <= 0) return value
    val rem = value % step
    return if (rem == 0) value else value + (step - rem)
}

fun bitmapBytes(width: Int, height: Int, bytesPerPixel: Int = 4): Long =
    width.toLong().coerceAtLeast(0L) * height.toLong().coerceAtLeast(0L) * bytesPerPixel.toLong().coerceAtLeast(0L)

/**
 * Returns the source rectangle visible when [imageWidth] x [imageHeight] is drawn center-cropped
 * into [viewWidth] x [viewHeight]. Used to sample brightness from what the user actually sees.
 */
fun centerCropRect(imageWidth: Int, imageHeight: Int, viewWidth: Int, viewHeight: Int): CropRect {
    if (imageWidth <= 0 || imageHeight <= 0) return CropRect(0, 0, 0, 0)
    if (viewWidth <= 0 || viewHeight <= 0) return CropRect(0, 0, imageWidth, imageHeight)
    val imageAspect = imageWidth.toDouble() / imageHeight.toDouble()
    val viewAspect = viewWidth.toDouble() / viewHeight.toDouble()
    return if (imageAspect > viewAspect) {
        val visibleW = (imageHeight * viewAspect).roundToInt().coerceIn(1, imageWidth)
        CropRect((imageWidth - visibleW) / 2, 0, visibleW, imageHeight)
    } else {
        val visibleH = (imageWidth / viewAspect).roundToInt().coerceIn(1, imageHeight)
        CropRect(0, (imageHeight - visibleH) / 2, imageWidth, visibleH)
    }
}

/**
 * True when the decoded bitmap must be drawn onto a fresh opaque [WALLPAPER_BACKDROP_ARGB] canvas
 * before JPEG encoding (strips transparency and HDR gainmaps).
 */
fun shouldFlattenBitmap(hasAlpha: Boolean, hasGainmap: Boolean): Boolean = hasAlpha || hasGainmap

/** WCAG 2.1 sRGB relative luminance for an opaque ARGB pixel. */
fun relativeLuminance(argb: Int): Float {
    val r = linearize(((argb ushr 16) and 0xFF) / 255f)
    val g = linearize(((argb ushr 8) and 0xFF) / 255f)
    val b = linearize((argb and 0xFF) / 255f)
    return 0.2126f * r + 0.7152f * g + 0.0722f * b
}

private fun linearize(srgb: Float): Float =
    if (srgb <= 0.04045f) srgb / 12.92f else ((srgb + 0.055f) / 1.055f).pow(2.4f)

/** Composites [topArgb] over [bottomArgb] in sRGB and returns the resulting opaque ARGB color. */
fun blendOver(topArgb: Int, bottomArgb: Int): Int {
    val a = ((topArgb ushr 24) and 0xFF) / 255f
    val inv = 1f - a
    val r = (((topArgb ushr 16) and 0xFF) * a + ((bottomArgb ushr 16) and 0xFF) * inv).roundToInt().coerceIn(0, 255)
    val g = (((topArgb ushr 8) and 0xFF) * a + ((bottomArgb ushr 8) and 0xFF) * inv).roundToInt().coerceIn(0, 255)
    val b = ((topArgb and 0xFF) * a + (bottomArgb and 0xFF) * inv).roundToInt().coerceIn(0, 255)
    return (0xFF shl 24) or (r shl 16) or (g shl 8) or b
}

fun contrastRatio(l1: Float, l2: Float): Float {
    val light = max(l1, l2)
    val dark = min(l1, l2)
    return (light + 0.05f) / (dark + 0.05f)
}

/**
 * Decides whether home app names need a dark shade behind them to stay readable.
 * Uses the 90th-percentile luminance of [pixelsArgb] after applying the dim overlay so bright
 * patches on an otherwise dark picture still stay legible.
 */
fun needsLabelShade(hasWallpaper: Boolean, dimPercent: Int, pixelsArgb: IntArray): Boolean {
    if (!hasWallpaper) return false
    val alpha = (clampDimPercent(dimPercent) / 100f * 255f).roundToInt().coerceIn(0, 255)
    val scrimArgb = alpha shl 24
    val textLum = relativeLuminance(TEXT_LUMINANCE_ARGB)
    if (pixelsArgb.isEmpty()) {
        val whiteAfterDim = relativeLuminance(blendOver(scrimArgb, 0xFFFFFFFF.toInt()))
        return contrastRatio(textLum, whiteAfterDim) < MIN_READABLE_CONTRAST
    }
    val lums = FloatArray(pixelsArgb.size) { i ->
        val opaque = pixelsArgb[i] or (0xFF shl 24)
        relativeLuminance(blendOver(scrimArgb, opaque))
    }
    lums.sort()
    val p90Index = ((lums.size - 1) * 0.9f).roundToInt().coerceIn(0, lums.lastIndex)
    return contrastRatio(textLum, lums[p90Index]) < MIN_READABLE_CONTRAST
}

fun isOutOfSpaceError(error: Throwable, platformCheck: (Throwable) -> Boolean = { false }): Boolean {
    var current: Throwable? = error
    val seen = HashSet<Throwable>()
    while (current != null && seen.add(current)) {
        if (platformCheck(current)) return true
        val msg = current.message.orEmpty()
        if (msg.contains("No space left", ignoreCase = true) ||
            msg.contains("ENOSPC", ignoreCase = true) ||
            msg.contains("disk full", ignoreCase = true)
        ) {
            return true
        }
        current = current.cause
    }
    return false
}

data class WallpaperCacheKey(val revision: Long, val width: Int, val height: Int)

/**
 * Thread-safe LRU cache keyed by wallpaper revision and decoded pixel dimensions, bounded by
 * [maxBytes]. Entries bound to active holders (open Flex displays or Settings preview) are never
 * evicted while in use. When the last holder unbinds, all unshown entries are dropped.
 */
class SizedWallpaperCache<T : Any>(private val maxBytes: Long = MAX_WALLPAPER_CACHE_BYTES) {
    private class Entry<T>(val value: T, val bytes: Long)

    private val budget = maxBytes.coerceAtLeast(0L)
    private val entries = LinkedHashMap<WallpaperCacheKey, Entry<T>>(8, 0.75f, true)
    private val holders = HashMap<Any, WallpaperCacheKey>()
    private val refCounts = HashMap<WallpaperCacheKey, Int>()
    private var totalBytes: Long = 0L

    @Synchronized
    fun get(key: WallpaperCacheKey): T? = entries[key]?.value

    @Synchronized
    fun put(key: WallpaperCacheKey, value: T, bytes: Long) {
        val safeBytes = bytes.coerceAtLeast(0L)
        entries.remove(key)?.let { totalBytes -= it.bytes }
        entries[key] = Entry(value, safeBytes)
        totalBytes += safeBytes
        // Its holder binds it next: until then it is not in use, but about to be.
        evictOverBudget(keep = key)
    }

    @Synchronized
    fun bind(holder: Any, key: WallpaperCacheKey) {
        val prev = holders[holder]
        if (prev == key) return
        if (prev != null) decrementRef(prev)
        holders[holder] = key
        refCounts[key] = (refCounts[key] ?: 0) + 1
        evictOverBudget()
    }

    @Synchronized
    fun unbind(holder: Any) {
        val prev = holders.remove(holder) ?: return
        decrementRef(prev)
        if (holders.isEmpty()) {
            clear()
        } else {
            evictOverBudget()
        }
    }

    @Synchronized
    fun evictOtherRevisions(revision: Long) {
        val it = entries.entries.iterator()
        while (it.hasNext()) {
            val next = it.next()
            if (next.key.revision != revision && (refCounts[next.key] ?: 0) == 0) {
                totalBytes -= next.value.bytes
                it.remove()
            }
        }
    }

    @Synchronized
    fun clear() {
        entries.clear()
        totalBytes = 0L
    }

    @Synchronized
    fun size(): Int = entries.size

    @Synchronized
    fun byteSize(): Long = totalBytes

    private fun decrementRef(key: WallpaperCacheKey) {
        val next = (refCounts[key] ?: 0) - 1
        if (next <= 0) refCounts.remove(key) else refCounts[key] = next
    }

    private fun evictOverBudget(keep: WallpaperCacheKey? = null) {
        if (totalBytes <= budget) return
        val it = entries.entries.iterator()
        while (totalBytes > budget && it.hasNext()) {
            val next = it.next()
            if (next.key != keep && (refCounts[next.key] ?: 0) == 0) {
                totalBytes -= next.value.bytes
                it.remove()
            }
        }
    }
}

/** Deletes leftover `.tmp` files left behind if the process ended mid-write. */
fun cleanupWallpaperTempFiles(vararg targets: File) {
    for (target in targets) {
        val temp = tempFileFor(target)
        if (temp.exists()) temp.delete()
    }
}

internal fun tempFileFor(target: File): File = File(target.parentFile, "${target.name}.tmp")

/** Writes to a temp file, syncs it, and returns the temp file; deletes it if [write] throws. */
internal fun writeSyncedTemp(target: File, write: (OutputStream) -> Unit): File {
    val temp = tempFileFor(target)
    try {
        temp.parentFile?.mkdirs()
        temp.outputStream().use { out ->
            write(out)
            out.flush()
            out.fd.sync()
        }
        return temp
    } catch (t: Throwable) {
        temp.delete()
        throw t
    }
}

internal fun moveAtomically(temp: File, target: File) {
    Files.move(temp.toPath(), target.toPath(), ATOMIC_MOVE, REPLACE_EXISTING)
}
