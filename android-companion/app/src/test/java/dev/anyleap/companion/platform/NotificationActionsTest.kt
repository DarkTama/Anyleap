package dev.anyleap.companion.platform

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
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
}
