package dev.anyleap.companion.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.IOException

class WallpaperRulesTest {
    @Test
    fun dim_percent_clamps_to_zero_through_seventy_and_defaults_to_thirty_five() {
        assertEquals(35, DEFAULT_WALLPAPER_DIM)
        assertEquals(0, clampDimPercent(-10))
        assertEquals(0, clampDimPercent(0))
        assertEquals(35, clampDimPercent(35))
        assertEquals(70, clampDimPercent(70))
        assertEquals(70, clampDimPercent(100))
    }

    @Test
    fun summary_reflects_default_and_custom_wallpaper() {
        assertEquals("Default look", wallpaperSummary(WallpaperState(hasWallpaper = false)))
        assertEquals(
            "Custom picture · 35% dim",
            wallpaperSummary(WallpaperState(hasWallpaper = true, dimPercent = 35, revision = 1)),
        )
        assertEquals(
            "Custom picture · 0% dim",
            wallpaperSummary(WallpaperState(hasWallpaper = true, dimPercent = 0, revision = 2)),
        )
    }

    @Test
    fun scale_target_keeps_smaller_images_and_caps_long_side_at_2560() {
        assertEquals(PixelSize(1920, 1080), wallpaperScaleTarget(1920, 1080))
        assertEquals(PixelSize(2560, 1440), wallpaperScaleTarget(2560, 1440))
        assertEquals(PixelSize(2560, 1920), wallpaperScaleTarget(4000, 3000))
        assertEquals(PixelSize(1920, 2560), wallpaperScaleTarget(3000, 4000))
        // 200 MP phone photo scales down cleanly without rejection.
        val large = wallpaperScaleTarget(16384, 12288)
        assertEquals(PixelSize(2560, 1920), large)
    }

    @Test
    fun scale_target_rejects_broken_zero_negative_and_bomb_dimensions() {
        assertNull(wallpaperScaleTarget(0, 100))
        assertNull(wallpaperScaleTarget(100, 0))
        assertNull(wallpaperScaleTarget(-1, 100))
        assertNull(wallpaperScaleTarget(MAX_WALLPAPER_SOURCE_SIDE + 1, 100))
        assertNull(wallpaperScaleTarget(100, MAX_WALLPAPER_SOURCE_SIDE + 1))
        // Within per-side limit, but above total pixel limit (30000 * 30000 = 900 MP).
        assertNull(wallpaperScaleTarget(30_000, 30_000))
    }

    @Test
    fun scale_target_handles_very_wide_and_very_tall_images_without_zero_side() {
        val wide = wallpaperScaleTarget(10_000, 100)
        assertEquals(PixelSize(2560, 26), wide)

        val extremeWide = wallpaperScaleTarget(10_000, 1)
        assertEquals(PixelSize(2560, 1), extremeWide)

        val tall = wallpaperScaleTarget(100, 10_000)
        assertEquals(PixelSize(26, 2560), tall)

        val extremeTall = wallpaperScaleTarget(1, 10_000)
        assertEquals(PixelSize(1, 2560), extremeTall)
    }

    @Test
    fun display_decode_target_covers_view_without_upscaling_or_full_original() {
        // 2560x1920 image on 1280x720 window -> decode at 1280x960 (covers width, crops height).
        assertEquals(
            PixelSize(1280, 960),
            displayDecodeTarget(imageWidth = 2560, imageHeight = 1920, viewWidth = 1280, viewHeight = 720),
        )
        // 2560x1440 image on 800x1280 portrait window -> decode at 2276x1280 (covers height, crops width).
        val portrait = displayDecodeTarget(imageWidth = 2560, imageHeight = 1440, viewWidth = 800, viewHeight = 1280)
        assertNotNull(portrait)
        assertTrue(portrait!!.width >= 800 && portrait.height == 1280)
        assertTrue(portrait.width < 2560)
        // Smaller source than view -> never upscale during decode.
        assertEquals(
            PixelSize(800, 600),
            displayDecodeTarget(imageWidth = 800, imageHeight = 600, viewWidth = 1920, viewHeight = 1080),
        )
        // Panorama on landscape window -> keep full width up to 2560, never upscale height.
        assertEquals(
            PixelSize(2560, 100),
            displayDecodeTarget(imageWidth = 2560, imageHeight = 100, viewWidth = 1280, viewHeight = 720),
        )
        // Very tall image on narrow window -> never zero side.
        val tall = displayDecodeTarget(imageWidth = 1, imageHeight = 2560, viewWidth = 400, viewHeight = 800)
        assertEquals(PixelSize(1, 2560), tall)
        // Unmeasured view falls back to capped image size.
        assertEquals(
            PixelSize(2560, 1440),
            displayDecodeTarget(imageWidth = 4000, imageHeight = 2250, viewWidth = 0, viewHeight = 0),
        )
        // Broken image bounds return null.
        assertNull(displayDecodeTarget(imageWidth = 0, imageHeight = 1000, viewWidth = 1280, viewHeight = 720))
    }

    @Test
    fun label_shade_turns_on_for_white_picture_and_off_for_default_or_dark() {
        val white = IntArray(16) { 0xFFFFFFFF.toInt() }
        val dark = IntArray(16) { 0xFF12141F.toInt() }
        val mostlyDarkWithWhitePatch = IntArray(10) { idx ->
            if (idx == 9) 0xFFFFFFFF.toInt() else 0xFF12141F.toInt()
        }

        // Default look never adds a shade.
        assertFalse(needsLabelShade(hasWallpaper = false, dimPercent = 0, pixelsArgb = white))
        // White picture at 0%, 35% (default), and 60% needs a shade for readable app names.
        assertTrue(needsLabelShade(hasWallpaper = true, dimPercent = 0, pixelsArgb = white))
        assertTrue(needsLabelShade(hasWallpaper = true, dimPercent = 35, pixelsArgb = white))
        assertTrue(needsLabelShade(hasWallpaper = true, dimPercent = 60, pixelsArgb = white))
        // At 70% dim on white, contrast against TEXT (#C9CBD6) exceeds 4.5:1 so no shade is needed.
        assertFalse(needsLabelShade(hasWallpaper = true, dimPercent = 70, pixelsArgb = white))
        // Dark picture needs no shade even at 0% dim.
        assertFalse(needsLabelShade(hasWallpaper = true, dimPercent = 0, pixelsArgb = dark))
        // Picture with a bright region (90th percentile white) still gets a shade at low dim.
        assertTrue(needsLabelShade(hasWallpaper = true, dimPercent = 35, pixelsArgb = mostlyDarkWithWhitePatch))
        // Empty sample fails closed to safe shade when a wallpaper is active at low dim.
        assertTrue(needsLabelShade(hasWallpaper = true, dimPercent = 35, pixelsArgb = IntArray(0)))
    }

    @Test
    fun label_shade_contrast_math_keeps_app_names_readable_on_white() {
        val textLum = relativeLuminance(0xFFC9CBD6.toInt())
        val shadeOverWhite0 = blendOver(topArgb = 0xC712141F.toInt(), bottomArgb = 0xFFFFFFFF.toInt())
        val ratio = contrastRatio(textLum, relativeLuminance(shadeOverWhite0))
        assertTrue("Expected AA contrast >= 4.5 on white at 0% dim, got $ratio", ratio >= 4.5f)
    }

    @Test
    fun visible_crop_bounds_match_center_crop_for_wide_and_tall_images() {
        val wideCrop = centerCropRect(imageWidth = 2560, imageHeight = 100, viewWidth = 1280, viewHeight = 720)
        // Visible slice is horizontally centered and uses full height.
        assertEquals(0, wideCrop.top)
        assertEquals(100, wideCrop.height)
        assertTrue(wideCrop.width < 2560)
        assertEquals((2560 - wideCrop.width) / 2, wideCrop.left)

        val tallCrop = centerCropRect(imageWidth = 100, imageHeight = 2560, viewWidth = 1280, viewHeight = 720)
        // Visible slice is vertically centered and uses full width.
        assertEquals(0, tallCrop.left)
        assertEquals(100, tallCrop.width)
        assertTrue(tallCrop.height < 2560)
        assertEquals((2560 - tallCrop.height) / 2, tallCrop.top)
    }

    @Test
    fun should_flatten_transparent_images_onto_dark_backdrop() {
        assertTrue(shouldFlattenBitmap(hasAlpha = true, hasGainmap = false))
        assertTrue(shouldFlattenBitmap(hasAlpha = false, hasGainmap = true))
        assertFalse(shouldFlattenBitmap(hasAlpha = false, hasGainmap = false))
    }

    @Test
    fun out_of_space_detection_checks_cause_chain_and_messages() {
        assertTrue(isOutOfSpaceError(IOException("No space left on device")))
        assertTrue(isOutOfSpaceError(IOException("write failed", IOException("ENOSPC"))))
        assertTrue(isOutOfSpaceError(IOException("disk full")))
        assertFalse(isOutOfSpaceError(IOException("permission denied")))
    }

    @Test
    fun error_text_gives_plain_messages_and_null_when_saved_or_cancelled() {
        assertNull(wallpaperErrorText(WallpaperImportResult.Saved(1)))
        assertNull(wallpaperErrorText(WallpaperImportResult.NoSource))
        assertNotNull(wallpaperErrorText(WallpaperImportResult.InvalidImage))
        assertNotNull(wallpaperErrorText(WallpaperImportResult.TooLarge))
        assertNotNull(wallpaperErrorText(WallpaperImportResult.NoSpace))
        assertNotNull(wallpaperErrorText(WallpaperImportResult.Failed))
    }

    @Test
    fun sized_cache_shares_same_size_between_two_displays_and_keeps_one_per_size() {
        val cache = SizedWallpaperCache<String>(maxEntries = 3)
        val sameA = WallpaperCacheKey(revision = 1, width = 1280, height = 960)
        val sameB = WallpaperCacheKey(revision = 1, width = 1280, height = 960)
        val other = WallpaperCacheKey(revision = 1, width = 800, height = 1280)

        cache.put(sameA, "decoded-1280x960")
        // Second Flex display of the same size reuses the one decoded picture.
        assertEquals("decoded-1280x960", cache.get(sameB))
        // Different Flex display size gets its own entry.
        cache.put(other, "decoded-800x1280")
        assertEquals(2, cache.size())
        assertEquals("decoded-1280x960", cache.get(sameA))
        assertEquals("decoded-800x1280", cache.get(other))
    }

    @Test
    fun sized_cache_evicts_old_revisions_and_respects_lru_bound() {
        val cache = SizedWallpaperCache<String>(maxEntries = 2)
        val k1 = WallpaperCacheKey(revision = 1, width = 100, height = 100)
        val k2 = WallpaperCacheKey(revision = 1, width = 200, height = 200)
        val k3 = WallpaperCacheKey(revision = 1, width = 300, height = 300)
        cache.put(k1, "a")
        cache.put(k2, "b")
        // Touch k1 so k2 is least recently used.
        assertEquals("a", cache.get(k1))
        cache.put(k3, "c")
        assertEquals("a", cache.get(k1))
        assertNull(cache.get(k2))
        assertEquals("c", cache.get(k3))

        // New wallpaper revision clears stale revision entries.
        val kNew = WallpaperCacheKey(revision = 2, width = 100, height = 100)
        cache.evictOtherRevisions(2)
        assertEquals(0, cache.size())
        cache.put(kNew, "fresh")
        assertEquals("fresh", cache.get(kNew))
    }

    @Test
    fun orientation_helper_marks_exif_90_and_270_as_swapped() {
        assertFalse(exifSwapsAxes(1))
        assertFalse(exifSwapsAxes(3))
        assertTrue(exifSwapsAxes(6))
        assertTrue(exifSwapsAxes(8))
    }
}
