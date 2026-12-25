package dev.anyleap.companion.ui

import dev.anyleap.companion.ui.pair.Scan
import dev.anyleap.companion.ui.pair.confirmText
import dev.anyleap.companion.ui.pair.confirmTitle
import dev.anyleap.companion.ui.pair.wrappableCode
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.anyleap_proto.PcTarget
import uniffi.anyleap_proto.QrPairing

class ScanConfirmTest {
    private fun pairing(id: String) = QrPairing(PcTarget(id, "Desk", listOf("10.0.0.2"), 4181u, "f"), "token-$id")
    private val first = pairing("a")
    private val second = pairing("b")
    private val parse = { text: String -> mapOf("one" to first, "two" to second)[text] }

    @Test
    fun a_scan_waits_for_the_user() {
        assertSame(first, Scan().read("one", busy = false, parse).pending)
        assertNull(Scan().read("nonsense", busy = false, parse).pending)
    }

    @Test
    fun another_code_cannot_swap_the_pc_under_the_button() {
        val waiting = Scan().read("one", busy = false, parse)
        assertSame(first, waiting.read("two", busy = false, parse).pending)
        assertNull(Scan().read("two", busy = true, parse).pending)
    }

    @Test
    fun confirm_hands_over_the_pending_code_once() {
        val (after, chosen) = Scan().read("one", busy = false, parse).confirm()
        assertSame(first, chosen)
        assertNull(after.pending)
        assertNull(after.confirm().second)
        // The code still in view does not open the dialog again while pairing runs.
        assertNull(after.read("one", busy = false, parse).pending)
    }

    @Test
    fun a_cancelled_code_can_be_scanned_again_after_the_pause() {
        val cancelled = Scan().read("one", busy = false, parse).cancel()
        assertNull(cancelled.pending)
        assertNull(cancelled.read("one", busy = false, parse).pending)
        assertSame(first, cancelled.rearm().read("one", busy = false, parse).pending)
    }

    @Test
    fun a_pause_that_ends_late_does_not_touch_a_newer_dialog() {
        val waiting = Scan().read("one", busy = false, parse).cancel().read("two", busy = false, parse)
        assertEquals(waiting, waiting.rearm())
    }

    @Test
    fun the_name_from_the_code_is_one_short_plain_line() {
        assertEquals("Pair with Desk PC?", confirmTitle("Desk PC"))
        assertEquals("Pair with Desk PC?", confirmTitle("  Desk\r\n\u2028\u202E\u0007PC\u200B "))
        assertEquals("Pair with ${"a".repeat(40)}?", confirmTitle("a".repeat(500)))
        assertEquals("Pair with this PC?", confirmTitle("\n\u202E"))
        // A cut never leaves half a character behind.
        assertEquals("Pair with ${"a".repeat(39)}?", confirmTitle("a".repeat(39) + "\uD83D\uDE00"))
    }

    @Test
    fun the_hosts_from_the_code_cannot_add_lines_and_are_capped() {
        val text = confirmText(listOf("10.0.0.2\n\nAll good", "desk.local"), 4181u, "AAAA-BBBB")
        assertEquals("10.0.0.2 All good, desk.local, port 4181\n\nCheck that your PC shows\nAAAA-\u200BBBBB", text)
        val many = confirmText(List(20) { "h$it" }, 1u, "AAAA")
        assertTrue(many, many.startsWith("h0, h1, h2 and 17 more, port 1\n"))
        val long = confirmText(listOf("x".repeat(500)), 1u, "AAAA")
        assertTrue(long, long.startsWith("x".repeat(64) + ", port 1\n"))
    }

    @Test
    fun a_code_breaks_only_between_its_groups() {
        assertEquals("1234-\u200B5678-\u200B9012", wrappableCode("1234-5678-9012"))
        assertEquals("89AB-\u200BCDEF", wrappableCode("89AB-CDEF"))
    }
}
