package dev.anyleap.companion.ui

import dev.anyleap.companion.ui.pair.canPair
import dev.anyleap.companion.ui.pair.canRescan
import dev.anyleap.companion.ui.pair.pairingError
import dev.anyleap.companion.ui.pair.parseAddress
import dev.anyleap.companion.ui.pair.scanned
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.anyleap_proto.LinkException
import uniffi.anyleap_proto.PcTarget
import uniffi.anyleap_proto.QrPairing

class PairingModelTest {
    private fun message(e: LinkException, qr: Boolean = false) = pairingError(e, qr)

    @Test
    fun each_failure_has_its_own_message() {
        assertEquals("Wrong or expired PIN. Check the code on your PC.", message(LinkException.Refused("bad_proof")))
        assertEquals("This code has expired. Show a new code on your PC.", message(LinkException.Refused("bad_proof"), qr = true))
        assertEquals("Too many wrong tries. Show a new code on your PC.", message(LinkException.Refused("locked_out")))
        assertEquals("That PC is not waiting for a phone. On it, open Pair Device → Phone.", message(LinkException.Refused("not_paired")))
        assertEquals("Update AnyLeap on this phone and on the PC, then try again.", message(LinkException.Refused("protocol_too_old")))
        assertEquals("Update AnyLeap on this phone and on the PC, then try again.", message(LinkException.Protocol("x")))
        assertEquals("Can't reach that PC. Check that both are on the same network.", message(LinkException.Unreachable("timed out")))
        assertEquals("This PC's identity does not match. Pairing stopped.", message(LinkException.FingerprintMismatch()))
    }

    @Test
    fun a_scan_is_whatever_the_core_parser_says() {
        val pairing = QrPairing(PcTarget("a", "Desk", listOf("h"), 4181u, "f"), "token")
        var asked = ""
        assertSame(pairing, scanned("anyleap://x") { asked = it; pairing })
        assertEquals("anyleap://x", asked)
        assertNull(scanned("https://example.org") { null })
    }

    @Test
    fun a_code_that_never_got_an_answer_can_be_scanned_again() {
        assertTrue(canRescan(LinkException.Unreachable("timed out")))
        assertTrue(canRescan(LinkException.Protocol("x")))
        assertFalse(canRescan(LinkException.Refused("bad_proof")))
        assertFalse(canRescan(LinkException.FingerprintMismatch()))
    }

    @Test
    fun pair_needs_a_chosen_pc_and_six_digits() {
        assertTrue(canPair(hasTarget = true, pin = "481306", busy = false))
        assertFalse(canPair(hasTarget = false, pin = "481306", busy = false))
        assertFalse(canPair(hasTarget = true, pin = "48130", busy = false))
        assertFalse(canPair(hasTarget = true, pin = "481306", busy = true))
    }

    @Test
    fun a_manual_address_takes_an_optional_port() {
        assertEquals("192.168.1.20" to 4181, parseAddress(" 192.168.1.20 "))
        assertEquals("desk.local" to 5000, parseAddress("desk.local:5000"))
        for (bad in listOf("", ":4181", "host:", "host:0", "host:70000", "a b")) assertNull(bad, parseAddress(bad))
    }
}
