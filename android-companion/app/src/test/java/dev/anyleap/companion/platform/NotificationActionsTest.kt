package dev.anyleap.companion.platform

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.anyleap_proto.ActionResult

class NotificationActionsTest {
    @Test
    fun a_notification_that_is_no_longer_up_is_gone() {
        for (kind in ActionKind.entries) {
            assertEquals(ActionResult.GONE, decide(active = false, clearable = true, hasReply = true, kind = kind))
        }
    }

    @Test
    fun only_a_clearable_notification_is_dismissed() {
        assertEquals(ActionResult.NOT_ALLOWED, decide(true, clearable = false, hasReply = true, kind = ActionKind.DISMISS))
        assertNull(decide(true, clearable = true, hasReply = false, kind = ActionKind.DISMISS))
    }

    @Test
    fun only_a_notification_with_a_reply_box_is_answered() {
        assertEquals(ActionResult.NOT_ALLOWED, decide(true, clearable = true, hasReply = false, kind = ActionKind.REPLY))
        assertNull(decide(true, clearable = false, hasReply = true, kind = ActionKind.REPLY))
    }

    @Test
    fun a_blocked_apps_notification_cannot_be_acted_on() {
        val forwarded = { name: String -> name != "blocked.app" }
        assertTrue(canAct("mail.app", "dev.self", forwarded))
        assertFalse(canAct("blocked.app", "dev.self", forwarded))
        assertFalse(canAct("dev.self", "dev.self", forwarded))
        // An unreadable store forwards nothing: nothing can be acted on either.
        assertFalse(canAct("mail.app", "dev.self") { false })
    }

    @Test
    fun the_right_is_checked_when_the_request_runs() {
        assertEquals(ActionResult.NOT_ALLOWED, decideForwarding(mayManage = false, known = true, readable = true))
        // A PC without the right learns nothing about what is installed or readable.
        assertEquals(ActionResult.NOT_ALLOWED, decideForwarding(mayManage = false, known = false, readable = false))
        assertEquals(ActionResult.FAILED, decideForwarding(mayManage = true, known = true, readable = false))
        assertEquals(ActionResult.GONE, decideForwarding(mayManage = true, known = false, readable = true))
        assertNull(decideForwarding(mayManage = true, known = true, readable = true))
    }
}
