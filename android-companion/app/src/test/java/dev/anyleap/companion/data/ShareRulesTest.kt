package dev.anyleap.companion.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.anyleap_proto.LinkState

class ShareRulesTest {
    private fun pc(name: String, reach: Reach) = ShareablePc(name.lowercase(), name, reach)

    @Test
    fun only_content_uris_of_other_apps_are_taken() {
        assertTrue(uriAllowed("content", "com.example.gallery.files", "dev.anyleap.companion"))
        assertFalse(uriAllowed("file", "", "dev.anyleap.companion"))
        assertFalse(uriAllowed("http", "example.com", "dev.anyleap.companion"))
        assertFalse(uriAllowed(null, null, "dev.anyleap.companion"))
        assertFalse(uriAllowed("content", "", "dev.anyleap.companion"))
        assertFalse(uriAllowed("content", "dev.anyleap.companion", "dev.anyleap.companion"))
        assertFalse(uriAllowed("content", "dev.anyleap.companion.files", "dev.anyleap.companion"))
        // A look-alike authority is another app's.
        assertTrue(uriAllowed("content", "dev.anyleap.companionx", "dev.anyleap.companion"))
    }

    @Test
    fun text_over_a_mebibyte_of_utf8_is_too_large() {
        assertFalse(textTooLarge("a".repeat(MAX_SHARE_TEXT_BYTES)))
        assertTrue(textTooLarge("a".repeat(MAX_SHARE_TEXT_BYTES + 1)))
        // Bytes, not characters: two-byte letters fill the limit in half the characters.
        assertTrue(textTooLarge("é".repeat(MAX_SHARE_TEXT_BYTES / 2 + 1)))
        assertFalse(textTooLarge("é".repeat(MAX_SHARE_TEXT_BYTES / 2)))
    }

    @Test
    fun a_size_is_announced_only_when_the_descriptor_and_the_provider_do_not_disagree() {
        assertEquals(500L, knownSize(500, 500))
        assertEquals(500L, knownSize(500, null))
        assertEquals(500L, knownSize(500, -1))
        assertEquals(0L, knownSize(0, 0))
        assertNull(knownSize(500, 400))
        // A pipe or a stream has no size of its own, whatever the provider says.
        assertNull(knownSize(-1, 500))
        assertNull(knownSize(-1, null))
    }

    @Test
    fun a_name_keeps_its_last_segment_only() {
        assertEquals("a.txt", cleanName("../../etc/a.txt"))
        assertEquals("a.txt", cleanName("C:\\x\\a.txt"))
        assertEquals("file", cleanName(null))
        assertEquals("file", cleanName("dir/"))
        assertEquals("file", cleanName("  "))
    }

    @Test
    fun the_summary_names_the_first_file_and_counts_the_rest() {
        assertEquals("IMG_01.jpg and 2 more, 14.2 MB", shareSummary(listOf("IMG_01.jpg", "b", "c"), 14_200_000))
        assertEquals("a.txt", shareSummary(listOf("a.txt"), null))
        assertEquals("a.txt, 900 B", shareSummary(listOf("a.txt"), 900))
    }

    @Test
    fun an_online_pc_that_is_too_old_is_not_ready() {
        assertEquals(Reach.Ready, reachOf(LinkState.Online, true))
        assertEquals(Reach.TooOld, reachOf(LinkState.Online, false))
        assertEquals(Reach.Offline, reachOf(LinkState.Connecting, true))
        assertEquals(Reach.Offline, reachOf(LinkState.Offline("x"), true))
        assertEquals(Reach.Offline, reachOf(null, false))
    }

    @Test
    fun the_stage_follows_how_many_pcs_are_ready() {
        val none = listOf(pc("A", Reach.Offline), pc("B", Reach.TooOld))
        assertEquals(ShareStage.Waiting, stageFor(false, emptyList()))
        assertEquals(ShareStage.Waiting, stageFor(false, none))
        val one = listOf(pc("A", Reach.Ready), pc("B", Reach.Offline), pc("C", Reach.TooOld))
        assertEquals(ShareStage.Counting(one[0]), stageFor(false, one))
        val two = listOf(pc("A", Reach.Ready), pc("B", Reach.Ready))
        assertEquals(ShareStage.Choose(two), stageFor(false, two))
        assertEquals(ShareStage.Preparing, stageFor(true, two))
    }

    @Test
    fun an_old_pc_next_to_no_other_is_never_the_one_connected_pc() {
        assertNull(soleReady(listOf(pc("A", Reach.TooOld))))
        assertEquals("A", soleReady(listOf(pc("A", Reach.Ready), pc("B", Reach.TooOld)))?.name)
    }

    @Test
    fun the_tile_says_what_it_will_do() {
        assertEquals("A", tileSubtitle(listOf(pc("A", Reach.Ready))))
        assertEquals("Choose a PC", tileSubtitle(listOf(pc("A", Reach.Ready), pc("B", Reach.Ready))))
        assertEquals("Update AnyLeap on this PC", tileSubtitle(listOf(pc("A", Reach.TooOld), pc("B", Reach.Offline))))
        assertEquals("No PC is connected", tileSubtitle(listOf(pc("A", Reach.Offline))))
        assertEquals("No PC is connected", tileSubtitle(emptyList()))
    }

    @Test
    fun the_clipboard_is_text_or_empty_or_too_large() {
        assertEquals(ClipRead.Text("hi", false), clipRead(true, "hi", false))
        assertEquals(ClipRead.Text("hi", true), clipRead(true, "hi", true))
        assertEquals(ClipRead.Empty, clipRead(true, null, false))
        assertEquals(ClipRead.Empty, clipRead(true, "  \n", false))
        // An image or a file: no text mime, whatever a text view of it would say.
        assertEquals(ClipRead.Empty, clipRead(false, "content://x", false))
        assertEquals(ClipRead.TooLarge, clipRead(true, "a".repeat(MAX_SHARE_TEXT_BYTES + 1), false))
    }

    @Test
    fun an_authority_with_a_user_id_is_judged_by_the_part_after_the_last_at() {
        assertFalse(uriAllowed("content", "0@dev.anyleap.companion", "dev.anyleap.companion"))
        assertFalse(uriAllowed("content", "10@dev.anyleap.companion.files", "dev.anyleap.companion"))
        assertTrue(uriAllowed("content", "0@com.example.gallery.files", "dev.anyleap.companion"))
        assertFalse(uriAllowed("content", "0@", "dev.anyleap.companion"))
    }

    @Test
    fun the_media_store_is_recognised_with_or_without_a_user_id() {
        assertTrue(isMediaUri("media"))
        assertTrue(isMediaUri("0@media"))
        assertFalse(isMediaUri("media.files"))
        assertFalse(isMediaUri("0@com.example.media"))
        assertFalse(isMediaUri(null))
    }

    @Test
    fun `a read grant on the intent covers the uris of its clip and no others`() {
        val read = 1
        val clip = listOf("content://media/external/images/media/1", "content://media/external/images/media/2")
        // The system refuses to start a screen with a grant the sender cannot give for a uri of the clip.
        assertTrue(grantedByIntent(read, clip, "content://media/external/images/media/2"))
        // A uri passed another way (the extra) is not covered by a grant given for the clip.
        assertFalse(grantedByIntent(read, clip, "content://media/external/images/media/3"))
        assertFalse(grantedByIntent(0, clip, "content://media/external/images/media/1"))
        assertFalse(grantedByIntent(read, emptyList(), "content://media/external/images/media/1"))
    }

    @Test
    fun `a media uri names its collection`() {
        org.junit.Assert.assertEquals("images", mediaCollection("/external/images/media/12"))
        org.junit.Assert.assertEquals("video", mediaCollection("/external_primary/video/media/3"))
        org.junit.Assert.assertNull(mediaCollection("/external/file/9"))
        org.junit.Assert.assertNull(mediaCollection(null))
    }

    @Test
    fun `a sender may share a media uri with a grant or with the photo permission for that collection`() {
        assertTrue(callerReadsMedia(granted = true, collection = null, holdsImages = false, holdsVideos = false))
        assertTrue(callerReadsMedia(false, "images", holdsImages = true, holdsVideos = false))
        assertTrue(callerReadsMedia(false, "video", holdsImages = false, holdsVideos = true))
        assertFalse(callerReadsMedia(false, "video", holdsImages = true, holdsVideos = false))
        assertFalse(callerReadsMedia(false, "images", holdsImages = false, holdsVideos = false))
        assertFalse(callerReadsMedia(false, null, holdsImages = true, holdsVideos = true))
    }

    @Test
    fun `only a media row or a picker uri can show that its sender may read it`() {
        fun row(path: String) = isMediaRow(path.split('/'))
        assertTrue(row("external/images/media/12"))
        assertTrue(row("external_primary/video/media/3"))
        assertTrue(row("external/audio/media/3"))
        assertTrue(row("external/file/9"))
        assertTrue(row("external/downloads/9"))
        assertTrue(row("external/images/media/RUID0123456789abcdef0123456789abcdef"))
        assertTrue(row("picker/0/com.android.providers.media.photopicker/media/1000000001"))
        assertTrue(row("picker_get_content/0/com.android.providers.media.photopicker/media/1"))
        assertTrue(row("picker_transcoded/0/com.android.providers.media.photopicker/media/1"))
        // The store answers "granted" to any app for these, so a grant of one proves nothing.
        assertFalse(row("external/images/thumbnails/12"))
        assertFalse(row("external/video/thumbnails/12"))
        assertFalse(row("external/images/media/12/thumbnail"))
        assertFalse(row("external/images/media"))
        assertFalse(row("external/audio/albumart/4"))
        assertFalse(row("external/images/media/x"))
        assertFalse(isMediaRow(listOf("external/images", "media", "1", "x")))
        assertFalse(isMediaRow(emptyList()))
    }

    @Test
    fun `the proof a media uri needs depends on the Android version`() {
        fun proof(sdk: Int) = mediaProof(sdk)
        org.junit.Assert.assertEquals(MediaProof.None, proof(29))
        org.junit.Assert.assertEquals(MediaProof.None, proof(30))
        org.junit.Assert.assertEquals(MediaProof.Grant, proof(31))
        org.junit.Assert.assertEquals(MediaProof.Grant, proof(34))
        org.junit.Assert.assertEquals(MediaProof.GrantOrCaller, proof(35))
        org.junit.Assert.assertEquals(MediaProof.GrantOrCaller, proof(36))
    }

    @Test
    fun `one media uri passes with the proof its Android version asks for`() {
        fun proven(sdk: Int, granted: Boolean, reads: Boolean) =
            mediaProven(sdk, listOf("a"), granted = { granted }, callerReads = { reads })
        assertTrue(proven(29, granted = false, reads = false))
        assertTrue(proven(30, granted = false, reads = false))
        for (sdk in listOf(31, 34)) {
            assertTrue(proven(sdk, granted = true, reads = false))
            assertFalse(proven(sdk, granted = false, reads = true))
        }
        for (sdk in listOf(35, 36)) {
            assertTrue(proven(sdk, granted = true, reads = false))
            assertTrue(proven(sdk, granted = false, reads = true))
            assertFalse(proven(sdk, granted = false, reads = false))
        }
    }

    @Test
    fun `below Android 15 the caller is never asked`() {
        for (sdk in listOf(29, 30, 31, 34)) {
            mediaProven(sdk, listOf("a"), granted = { false }, callerReads = { error("no caller API on $sdk") })
        }
    }

    @Test
    fun `several media uris pass only when every one of them does`() {
        val clip = listOf("content://media/external/images/media/1", "content://media/external/images/media/2")
        val missing = clip + "content://media/external/images/media/3"
        fun proven(sdk: Int, uris: List<String>, reads: (String) -> Boolean = { false }) =
            mediaProven(sdk, uris, granted = { grantedByIntent(1, clip, it) }, callerReads = reads)
        for (sdk in listOf(31, 34, 35, 36)) {
            assertTrue(proven(sdk, clip))
            // A stream that is not in the clip has no grant.
            assertFalse(proven(sdk, missing))
        }
        assertTrue(proven(29, missing))
        assertTrue(proven(30, missing))
        assertTrue(proven(35, missing) { it.endsWith("/3") })
        assertFalse(proven(34, missing) { true })
    }
}
