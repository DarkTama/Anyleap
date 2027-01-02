package dev.anyleap.companion.data

import java.io.File
import java.io.IOException
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class WallpaperStoreTest {
    @get:Rule val tmp = TemporaryFolder()

    private val imageFile get() = File(tmp.root, "flex-wallpaper.jpg")
    private val prefsFile get() = File(tmp.root, "flex-wallpaper.json")

    @Test
    fun starts_with_default_look_and_35_dim_when_files_are_absent() {
        val store = WallpaperStore(imageFile, prefsFile)
        assertEquals(WallpaperState(hasWallpaper = false, dimPercent = 35, revision = 0L), store.state.value)
    }

    @Test
    fun replace_persists_copy_increments_revision_and_survives_reload() {
        val store = WallpaperStore(imageFile, prefsFile)
        val bytes = byteArrayOf(0xFF.toByte(), 0xD8.toByte(), 0x01, 0x02, 0xFF.toByte(), 0xD9.toByte())

        val result = store.replaceFrom(declaredBytes = bytes.size.toLong()) { out ->
            out.write(bytes)
            null
        }
        assertTrue(result is WallpaperImportResult.Saved)
        assertEquals(WallpaperState(hasWallpaper = true, dimPercent = 35, revision = 1L), store.state.value)
        assertArrayEquals(bytes, imageFile.readBytes())

        val reloaded = WallpaperStore(imageFile, prefsFile)
        assertEquals(WallpaperState(hasWallpaper = true, dimPercent = 35, revision = 1L), reloaded.state.value)
        assertEquals(setOf("flex-wallpaper.jpg", "flex-wallpaper.json"), tmp.root.list()!!.toSet())
    }

    @Test
    fun huge_declared_file_is_rejected_without_replacing_existing_wallpaper() {
        val store = WallpaperStore(imageFile, prefsFile)
        val original = byteArrayOf(1, 2, 3, 4)
        store.replaceFrom(declaredBytes = 4L) { out ->
            out.write(original)
            null
        }

        val result = store.replaceFrom(declaredBytes = MAX_WALLPAPER_SOURCE_BYTES + 1L) {
            throw AssertionError("Encoder should not run for oversized file")
        }
        assertEquals(WallpaperImportResult.TooLarge, result)
        assertArrayEquals(original, imageFile.readBytes())
        assertEquals(1L, store.state.value.revision)
    }

    @Test
    fun full_storage_while_copying_keeps_old_wallpaper_and_removes_temp_files() {
        val store = WallpaperStore(imageFile, prefsFile)
        val original = byteArrayOf(10, 20, 30)
        store.replaceFrom(declaredBytes = 3L) { out ->
            out.write(original)
            null
        }
        assertTrue(store.setDim(50))

        val result = store.replaceFrom(declaredBytes = 100L) { out ->
            out.write(byteArrayOf(99, 98, 97))
            throw IOException("No space left on device")
        }
        assertEquals(WallpaperImportResult.NoSpace, result)
        assertArrayEquals(original, imageFile.readBytes())
        assertEquals(WallpaperState(hasWallpaper = true, dimPercent = 50, revision = 1L), store.state.value)
        assertFalse(File(tmp.root, "flex-wallpaper.jpg.tmp").exists())
        assertFalse(File(tmp.root, "flex-wallpaper.json.tmp").exists())
    }

    @Test
    fun broken_image_while_copying_keeps_old_wallpaper_and_removes_temp_files() {
        val store = WallpaperStore(imageFile, prefsFile)
        val original = byteArrayOf(10, 20, 30)
        store.replaceFrom(declaredBytes = 3L) { out ->
            out.write(original)
            null
        }

        val result = store.replaceFrom(declaredBytes = 50L) {
            WallpaperImportResult.InvalidImage
        }
        assertEquals(WallpaperImportResult.InvalidImage, result)
        assertArrayEquals(original, imageFile.readBytes())
        assertEquals(1L, store.state.value.revision)
        assertFalse(File(tmp.root, "flex-wallpaper.jpg.tmp").exists())
        assertFalse(File(tmp.root, "flex-wallpaper.json.tmp").exists())
    }

    @Test
    fun empty_output_is_rejected_and_keeps_old_wallpaper() {
        val store = WallpaperStore(imageFile, prefsFile)
        val original = byteArrayOf(10, 20, 30)
        store.replaceFrom(declaredBytes = 3L) { out ->
            out.write(original)
            null
        }

        val result = store.replaceFrom(declaredBytes = 10L) {
            null
        }
        assertEquals(WallpaperImportResult.InvalidImage, result)
        assertArrayEquals(original, imageFile.readBytes())
        assertEquals(1L, store.state.value.revision)
    }

    @Test
    fun leftover_temp_files_from_ended_process_are_cleaned_and_old_wallpaper_stays() {
        val original = byteArrayOf(7, 8, 9)
        imageFile.writeBytes(original)
        prefsFile.writeText("""{"dim":42,"revision":3}""")
        val imgTemp = File(tmp.root, "flex-wallpaper.jpg.tmp").apply { writeBytes(byteArrayOf(1, 2)) }
        val prefsTemp = File(tmp.root, "flex-wallpaper.json.tmp").apply { writeText("{partial") }

        val store = WallpaperStore(imageFile, prefsFile)
        assertFalse(imgTemp.exists())
        assertFalse(prefsTemp.exists())
        assertArrayEquals(original, imageFile.readBytes())
        assertEquals(WallpaperState(hasWallpaper = true, dimPercent = 42, revision = 3L), store.state.value)
    }

    @Test
    fun set_dim_clamps_persists_and_does_not_bump_revision() {
        val store = WallpaperStore(imageFile, prefsFile)
        store.replaceFrom(declaredBytes = 2L) { out ->
            out.write(byteArrayOf(1, 2))
            null
        }
        assertTrue(store.setDim(95))
        assertEquals(WallpaperState(hasWallpaper = true, dimPercent = 70, revision = 1L), store.state.value)
        assertTrue(store.setDim(-5))
        assertEquals(WallpaperState(hasWallpaper = true, dimPercent = 0, revision = 1L), store.state.value)

        val reloaded = WallpaperStore(imageFile, prefsFile)
        assertEquals(0, reloaded.state.value.dimPercent)
        assertEquals(1L, reloaded.state.value.revision)
    }

    @Test
    fun reset_deletes_copy_resets_dim_and_bumps_revision() {
        val store = WallpaperStore(imageFile, prefsFile)
        store.replaceFrom(declaredBytes = 2L) { out ->
            out.write(byteArrayOf(1, 2))
            null
        }
        store.setDim(60)
        assertTrue(store.reset())
        assertFalse(imageFile.exists())
        assertEquals(WallpaperState(hasWallpaper = false, dimPercent = 35, revision = 2L), store.state.value)

        val reloaded = WallpaperStore(imageFile, prefsFile)
        assertEquals(WallpaperState(hasWallpaper = false, dimPercent = 35, revision = 2L), reloaded.state.value)
    }

    @Test
    fun damaged_prefs_file_falls_back_to_default_dim_while_keeping_valid_image() {
        imageFile.writeBytes(byteArrayOf(1, 2, 3))
        prefsFile.writeText("{not valid json")

        val store = WallpaperStore(imageFile, prefsFile)
        assertEquals(WallpaperState(hasWallpaper = true, dimPercent = 35, revision = 1L), store.state.value)
    }

    @Test
    fun prefs_move_failure_after_image_move_advances_revision_and_reports_truthfully() {
        val store = WallpaperStore(
            imageFile = imageFile,
            prefsFile = prefsFile,
            moveFile = { temp, target ->
                if (target == prefsFile) throw IOException("No space left on device")
                moveAtomically(temp, target)
            },
        )
        val fresh = byteArrayOf(5, 6, 7, 8)

        val result = store.replaceFrom(declaredBytes = fresh.size.toLong()) { out ->
            out.write(fresh)
            null
        }
        assertEquals(WallpaperImportResult.SavedWithoutPrefs(1L), result)
        assertEquals(1L, result.savedRevision)
        assertEquals(WallpaperState(hasWallpaper = true, dimPercent = 35, revision = 1L), store.state.value)
        assertArrayEquals(fresh, imageFile.readBytes())
        assertFalse(File(tmp.root, "flex-wallpaper.json.tmp").exists())
        val text = wallpaperErrorText(result)!!
        assertFalse(text.contains("previous wallpaper was kept", ignoreCase = true))
    }

    @Test
    fun missing_or_empty_image_counts_as_no_wallpaper() {
        prefsFile.writeText("""{"dim":50,"revision":2}""")
        assertFalse(WallpaperStore(imageFile, prefsFile).state.value.hasWallpaper)

        imageFile.writeBytes(byteArrayOf())
        assertFalse(WallpaperStore(imageFile, prefsFile).state.value.hasWallpaper)
    }
}
