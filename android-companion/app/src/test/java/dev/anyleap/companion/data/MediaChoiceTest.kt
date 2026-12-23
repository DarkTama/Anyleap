package dev.anyleap.companion.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.anyleap_proto.MediaItemWire
import uniffi.anyleap_proto.MediaMode

class MediaChoiceTest {
    private val none = MediaPerms(false, false, false)
    private val both = MediaPerms(true, true, false)

    @Test
    fun off_and_chosen_do_not_look_at_permissions() {
        assertEquals(MediaMode.OFF, modeOf(Choice.Off, both))
        assertEquals(MediaMode.CHOSEN, modeOf(Choice.Chosen, none))
        assertEquals(MediaMode.CHOSEN, modeOf(Choice.Chosen, both))
    }

    @Test
    fun all_depends_on_what_the_system_gave() {
        assertEquals(MediaMode.ALL, modeOf(Choice.All, both))
        assertEquals(MediaMode.LIMITED, modeOf(Choice.All, MediaPerms(true, false, false)))
        assertEquals(MediaMode.LIMITED, modeOf(Choice.All, MediaPerms(false, true, false)))
        assertEquals(MediaMode.LIMITED, modeOf(Choice.All, MediaPerms(false, false, true)))
        assertEquals(MediaMode.ALL, modeOf(Choice.All, MediaPerms(true, true, true)))
        assertEquals(MediaMode.OFF, modeOf(Choice.All, none))
        assertTrue(allIsBlocked(Choice.All, none))
        assertFalse(allIsBlocked(Choice.All, MediaPerms(false, false, true)))
        assertFalse(allIsBlocked(Choice.Off, none))
    }

    @Test
    fun permissions_per_android_version() {
        assertEquals(listOf("android.permission.READ_EXTERNAL_STORAGE"), mediaPermissionNames(29))
        assertEquals(listOf("android.permission.READ_EXTERNAL_STORAGE"), mediaPermissionNames(32))
        assertEquals(2, mediaPermissionNames(33).size)
        assertTrue("android.permission.READ_MEDIA_VISUAL_USER_SELECTED" in mediaPermissionNames(34))
        assertFalse("android.permission.READ_MEDIA_VISUAL_USER_SELECTED" in mediaPermissionNames(33))
        // Up to Android 12L one permission covers images and videos.
        assertEquals(MediaPerms(true, true, false), readPerms(31) { it.endsWith("READ_EXTERNAL_STORAGE") })
        assertEquals(none, readPerms(31) { it.endsWith("READ_MEDIA_IMAGES") })
        // On 13 the selection permission does not exist.
        assertEquals(MediaPerms(true, false, false), readPerms(33) { it.endsWith("READ_MEDIA_IMAGES") || it.endsWith("SELECTED") })
        // On 14 "select photos" gives only the selection permission.
        assertEquals(MediaPerms(false, false, true), readPerms(34) { it.endsWith("SELECTED") })
        assertEquals(MediaPerms(true, true, true), readPerms(36) { true })
    }

    @Test
    fun the_store_is_read_for_what_the_permissions_cover() {
        assertTrue(readsImages(MediaPerms(true, false, false)))
        assertFalse(readsVideos(MediaPerms(true, false, false)))
        assertTrue(readsImages(MediaPerms(false, false, true)) && readsVideos(MediaPerms(false, false, true)))
        assertFalse(readsImages(none) || readsVideos(none))
    }

    @Test
    fun ids_are_parsed_strictly() {
        assertEquals(MediaId.Image(42), parseMediaId("img:42"))
        assertEquals(MediaId.Video(0), parseMediaId("vid:0"))
        assertEquals(MediaId.Picked("0123456789abcdef"), parseMediaId("pick:0123456789abcdef"))
        for (bad in listOf(
            "", "img:", "img:-1", "img:01", "img: 1", "img:1 ", "img:1\n", "IMG:1", "img:1.0", "img:+1", "img:1/../2",
            "img:9999999999999999999", "vid:0x10", "pick:0123456789ABCDEF", "pick:0123456789abcde", "pick:0123456789abcdef0",
            "content://media/external/images/media/1", "/sdcard/a.jpg", "img:1:2", "photo:1", "1",
        )) assertNull("accepted <$bad>", parseMediaId(bad))
    }

    @Test
    fun a_picked_id_follows_the_uri_not_the_list() {
        val a = pickedId("content://media/picker/0/x/media/1")
        assertEquals(a, pickedId("content://media/picker/0/x/media/1"))
        assertNotEquals(a, pickedId("content://media/picker/0/x/media/2"))
        assertEquals(MediaId.Picked(a.removePrefix("pick:")), parseMediaId(a))
    }

    private fun item(id: String, modified: Long = 1, size: ULong = 10u, name: String = "n", album: String = "a", taken: Long = 0) =
        MediaItemWire(id, false, name, album, "image/jpeg", taken, modified, size, 0u, 0u, null)

    @Test
    fun the_version_changes_with_ids_time_size_and_mode_only() {
        val base = listVersion(MediaMode.ALL, listOf(item("img:1"), item("img:2")))
        assertEquals(base, listVersion(MediaMode.ALL, listOf(item("img:1"), item("img:2"))))
        assertNotEquals(base, listVersion(MediaMode.ALL, listOf(item("img:1"))))
        assertNotEquals(base, listVersion(MediaMode.ALL, listOf(item("img:1"), item("img:3"))))
        assertNotEquals(base, listVersion(MediaMode.ALL, listOf(item("img:1"), item("img:2", modified = 2))))
        assertNotEquals(base, listVersion(MediaMode.ALL, listOf(item("img:1"), item("img:2", size = 11u))))
        assertNotEquals(base, listVersion(MediaMode.ALL, listOf(item("img:1"), item("img:2", name = "renamed"))))
        assertNotEquals(base, listVersion(MediaMode.ALL, listOf(item("img:1"), item("img:2", album = "moved"))))
        assertNotEquals(base, listVersion(MediaMode.ALL, listOf(item("img:1"), item("img:2", taken = 5))))
        assertNotEquals(base, listVersion(MediaMode.LIMITED, listOf(item("img:1"), item("img:2"))))
        assertNotEquals(listVersion(MediaMode.OFF, emptyList()), listVersion(MediaMode.CHOSEN, emptyList()))
        // Two ids that would run together without a separator.
        assertNotEquals(listVersion(MediaMode.ALL, listOf(item("img:1"), item("img:2"))), listVersion(MediaMode.ALL, listOf(item("img:1img:2"))))
    }

    @Test
    fun sizes_are_clamped() {
        assertEquals(64, thumbPx(0u))
        assertEquals(64, thumbPx(63u))
        assertEquals(300, thumbPx(300u))
        assertEquals(1024, thumbPx(100000u))
        assertEquals(32, iconPx(1u))
        assertEquals(256, iconPx(4_000_000_000u))
        assertEquals(96, iconPx(96u))
    }

    @Test
    fun a_name_from_the_pc_is_made_safe() {
        assertEquals("a.txt", downloadName("a.txt"))
        assertEquals("a.txt", downloadName("..\\..\\x/y/a.txt"))
        assertEquals("ab.txt", downloadName("a\u0000b\u001f.txt\u007f"))
        assertEquals("file", downloadName(""))
        assertEquals("file", downloadName("dir/"))
        assertEquals("file", downloadName(".."))
        assertEquals("file", downloadName("  \u0001 "))
        assertEquals("file", downloadName("a/b/\u0007"))
    }

    @Test
    fun a_long_name_keeps_its_extension_and_stays_in_200_bytes() {
        val long = "x".repeat(300) + ".pdf"
        val out = downloadName(long)
        assertEquals(200, out.toByteArray().size)
        assertTrue(out.endsWith(".pdf"))
        // Multi-byte characters are cut on a character boundary.
        val wide = "é".repeat(150) + ".jpeg"
        val w = downloadName(wide)
        assertTrue(w.toByteArray().size <= 200)
        assertTrue(w.endsWith(".jpeg"))
        assertFalse(w.contains('\uFFFD'))
        val emoji = "\uD83D\uDE00".repeat(80) + ".png"
        assertTrue(downloadName(emoji).toByteArray().size <= 200)
        // An absurd extension does not eat the whole name.
        val odd = "a".repeat(10) + "." + "e".repeat(300)
        assertTrue(downloadName(odd).toByteArray().size <= 200)
        assertTrue(downloadName(odd).startsWith("aaaaaaaaaa"))
    }

    @Test
    fun the_type_comes_from_the_head_then_the_extension() {
        val ext = { e: String -> if (e == "pdf") "application/pdf" else null }
        assertEquals("image/png", downloadMime("image/png", "a.pdf", ext))
        assertEquals("application/pdf", downloadMime("", "a.PDF", ext))
        assertEquals("application/pdf", downloadMime("junk", "a.pdf", ext))
        assertEquals("application/octet-stream", downloadMime("", "a.zzz", ext))
        assertEquals("application/octet-stream", downloadMime("", "noext", ext))
        assertEquals("application/octet-stream", downloadMime("/", "a", ext))
    }

    @Test
    fun the_notice_counts_what_was_saved() {
        assertEquals("1 file is saved in Download.", savedNotice(1, 0))
        assertEquals("2 files are saved in Download. 1 did not arrive.", savedNotice(2, 1))
        assertEquals("0 files are saved in Download. 3 did not arrive.", savedNotice(0, 3))
    }

    @Test
    fun home_says_what_the_pcs_can_see() {
        assertTrue(photosSummary(Choice.Off, MediaMode.OFF, 0).startsWith("Off"))
        assertTrue(photosSummary(Choice.Chosen, MediaMode.CHOSEN, 0).contains("None yet"))
        assertTrue(photosSummary(Choice.Chosen, MediaMode.CHOSEN, 24).endsWith("24"))
        assertEquals("All photos and videos", photosSummary(Choice.All, MediaMode.ALL, 0))
        assertTrue(photosSummary(Choice.All, MediaMode.LIMITED, 0).startsWith("Limited"))
        assertTrue(photosSummary(Choice.All, MediaMode.OFF, 0).startsWith("Needs access"))
    }
}
