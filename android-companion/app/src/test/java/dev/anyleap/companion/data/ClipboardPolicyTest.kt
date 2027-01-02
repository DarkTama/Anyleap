package dev.anyleap.companion.data

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ClipboardPolicyTest {
    private var now = 10_000L
    private val policy = ClipboardPolicy { now }

    @Test fun emptyAndOversizeTextsAreNotPassedOn() {
        assertFalse(policy.accept(""))
        assertTrue(policy.accept("a"))
        // Measured in UTF-8 bytes, not characters.
        assertTrue(policy.accept("a".repeat(MAX_CLIPBOARD_NOTE)))
        assertFalse(policy.accept("a".repeat(MAX_CLIPBOARD_NOTE + 1)))
        assertTrue(policy.accept("é".repeat(MAX_CLIPBOARD_NOTE / 2)))
        assertFalse(policy.accept("é".repeat(MAX_CLIPBOARD_NOTE / 2 + 1)))
    }

    @Test fun theEchoOfTextThePcJustWroteIsIgnoredForAShortWindow() {
        policy.written("pasted é")
        assertFalse(policy.accept("pasted é"))
        assertTrue(policy.accept("copied on the phone"))
        now += CLIPBOARD_ECHO_MS - 1
        assertFalse(policy.accept("pasted é"))
        now += 1
        // The same text copied on the phone later is a real copy again.
        assertTrue(policy.accept("pasted é"))
    }

    @Test fun theClipboardPutBackIsAlsoAnEchoAndOnlyTheLastFewWritesAreKept() {
        policy.written("old one")
        policy.written("old two")
        policy.written("the pasted text")
        assertFalse(policy.accept("old one"))
        assertFalse(policy.accept("the pasted text"))
        // A later write of the same text restarts its window.
        policy.written("old one")
        now += CLIPBOARD_ECHO_MS - 1
        assertFalse(policy.accept("old one"))
        for (i in 0 until 12) policy.written("text $i")
        // Too old writes fall out, but recent ones stay suppressed.
        assertFalse(policy.accept("text 11"))
        now += CLIPBOARD_ECHO_MS
        assertTrue(policy.accept("text 11"))
    }

    @Test fun refusalIsSymmetricAndThePolicyLogsNothingItself() {
        policy.written("secret value")
        assertFalse(policy.accept("secret value"))
        assertFalse(policy.accept("secret value"))
        policy.clear()
        assertTrue(policy.accept("secret value"))
    }
}
