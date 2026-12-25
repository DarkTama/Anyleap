package dev.anyleap.companion.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class DownloadBookTest {
    @Test
    fun an_entry_made_after_the_request_is_gone_is_refused() {
        val e = Entries<String>()
        assertNull(e.markGone(7))
        assertFalse(e.add(7, "late"))
        // The refusal is used up: a later request with the same number starts clean.
        assertTrue(e.add(7, "again"))
        assertEquals("again", e.end(7))
    }

    @Test
    fun an_entry_that_exists_is_handed_back_when_the_request_goes() {
        val e = Entries<String>()
        assertTrue(e.add(1, "a"))
        assertEquals("a", e.markGone(1))
        assertNull(e.end(1))
        assertTrue(e.add(1, "b"))
    }

    @Test
    fun two_pcs_with_the_same_batch_number_are_counted_apart() {
        val t = Tallies()
        assertEquals(Tally(1, 0, false), t.add("a", 5, 2, true))
        assertEquals(Tally(1, 0, false), t.add("b", 5, 2, true))
        assertEquals(Tally(2, 0, true), t.add("a", 5, 2, true))
        assertEquals(Tally(2, 0, true), t.add("b", 5, 2, true))
    }

    @Test
    fun a_file_that_could_not_be_made_counts_as_failed_and_the_batch_still_finishes() {
        val t = Tallies()
        assertEquals(Tally(0, 1, false), t.add("a", 1, 2, false))
        assertEquals(Tally(1, 1, true), t.add("a", 1, 2, true))
        // The batch number can be used again after it finished.
        assertEquals(Tally(1, 0, false), t.add("a", 1, 3, true))
    }

    @Test
    fun the_notice_has_an_id_per_pc_and_batch() {
        assertNotEquals(noticeId("a", 5), noticeId("b", 5))
        assertNotEquals(noticeId("a", 5), noticeId("a", 6))
        assertTrue(noticeId("a", Long.MAX_VALUE) in 2000..2999)
        assertTrue(noticeId("zzzz", 0) in 2000..2999)
    }

    @Test
    fun the_caller_of_an_activity_is_known_from_android_15() {
        assertFalse(callerCheckable(33))
        assertFalse(callerCheckable(34))
        assertTrue(callerCheckable(35))
        assertTrue(callerCheckable(36))
    }
}
