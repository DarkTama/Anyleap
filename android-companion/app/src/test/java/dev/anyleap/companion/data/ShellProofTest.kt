package dev.anyleap.companion.data

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ShellProofTest {
    private var now = 0L
    private val proof = ShellProof { now }

    @Test
    fun a_number_handed_over_by_shell_is_seen() {
        proof.note(SHELL_UID, "ab12")
        assertTrue(proof.seen("ab12"))
    }

    @Test
    fun no_other_user_id_counts_and_none_takes_shells_number_away() {
        // An app, the system, root, and the shell of another user.
        for (uid in listOf(10_123, 1000, 0, 1_002_000)) {
            proof.note(uid, "ab12")
            assertFalse("$uid", proof.seen("ab12"))
        }
        proof.note(SHELL_UID, "ab12")
        proof.note(10_123, "cd34")
        assertFalse(proof.seen("cd34"))
        assertTrue(proof.seen("ab12"))
    }

    @Test
    fun a_number_counts_once() {
        proof.note(SHELL_UID, "ab12")
        assertTrue(proof.seen("ab12"))
        assertFalse(proof.seen("ab12"))
    }

    @Test
    fun a_number_counts_only_for_a_short_time() {
        proof.note(SHELL_UID, "ab12")
        now += PROOF_MS - 1
        assertTrue(proof.seen("ab12"))
        proof.note(SHELL_UID, "cd34")
        now += PROOF_MS
        assertFalse(proof.seen("cd34"))
    }

    @Test
    fun another_number_or_none_is_not_seen() {
        assertFalse(proof.seen("ab12"))
        proof.note(SHELL_UID, null)
        assertFalse(proof.seen("ab12"))
        proof.note(SHELL_UID, "cd34")
        assertFalse(proof.seen("ab12"))
    }
}
