package dev.anyleap.companion.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class SharingTest {
    private val paired = PairedPc("aaaa", "Desk", listOf("h"), 4181, "f".repeat(64), null, 100)
    private fun PairedPc.sent() = Triple(sendNotifications, sendMoney, sendPhotos)
    private val nothing = Triple(false, false, false)

    @Test
    fun a_new_pc_is_sent_nothing_until_the_user_answers() {
        val pc = freshPairing(paired, known = null)
        assertEquals(nothing, pc.sent())
        assertEquals(false, pc.chosen)
        assertEquals(false, pc.mayManage)
        assertEquals(false, pc.mayPlaySound)
        assertEquals(false, pc.mayHearSound)
        assertEquals(false, pc.mayUseMic)
        assertEquals(NEW_PC_FORM, pc.form())
        assertEquals(Choices(notifications = true, money = true, photos = false), NEW_PC_FORM)
    }

    @Test
    fun a_known_pc_paired_again_is_asked_again_with_its_earlier_choices() {
        val known = paired.copy(
            sendNotifications = false,
            sendMoney = true,
            sendPhotos = true,
            mayManage = true,
            mayControl = true,
            mayHearSound = true,
            mayUseMic = true,
        )
        val pc = freshPairing(
            paired.copy(mayControl = true, mayHearSound = true, mayUseMic = true),
            known,
        )
        assertEquals(false, pc.mayControl)
        assertEquals(false, pc.mayHearSound)
        assertEquals(false, pc.mayUseMic)
        assertEquals(nothing, pc.sent())
        assertEquals(false, pc.chosen)
        // May manage is never pre-set.
        assertEquals(false, pc.mayManage)
        assertEquals(Choices(notifications = false, money = true, photos = true), pc.form())
        // Left unanswered and paired a third time: the earlier answer is still the pre-set.
        assertEquals(pc.form(), freshPairing(paired, pc).form())
    }

    @Test
    fun the_answer_is_what_the_pc_is_sent() {
        val asked = freshPairing(paired, paired.copy(sendPhotos = false))
        val answered = asked.choosing(Choices(notifications = true, money = false, photos = true), mayManage = true)
        assertEquals(Triple(true, false, true), answered.sent())
        assertEquals(true, answered.chosen)
        assertEquals(true, answered.mayManage)
        assertNull(answered.earlier)
        // A switch on the PC's page leaves the manage right alone.
        assertEquals(true, answered.choosing(Choices(false, false, false)).mayManage)
    }
}
