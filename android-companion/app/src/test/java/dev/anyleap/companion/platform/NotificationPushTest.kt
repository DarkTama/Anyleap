package dev.anyleap.companion.platform

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import uniffi.anyleap_proto.ForwardingAppWire
import uniffi.anyleap_proto.NotifWire

class NotificationPushTest {
    private val none = { error("the notifications must not be read") }

    private fun notif() = NotifWire(
        key = "k", `package` = "p", appLabel = null, title = "t", text = "x", postedMs = 1, whenMs = 0,
        shortcut = null, conversationTitle = null, isGroup = false, isMessaging = false,
        messages = emptyList(), canReply = false, clearable = true,
    )

    @Test
    fun nothing_is_sent_before_the_listener_has_connected() {
        // Not even the empty set: a PC would take it for "this phone has no notifications".
        assertNull(notificationsToSend(everConnected = false, bound = false, choicesReadable = true, read = none))
        assertNull(notificationsToSend(everConnected = false, bound = false, choicesReadable = false, read = none))
    }

    @Test
    fun the_empty_set_is_sent_when_the_listener_is_lost_after_it_connected() {
        assertEquals(
            emptyList<NotifWire>(),
            notificationsToSend(everConnected = true, bound = false, choicesReadable = true, read = none),
        )
    }

    @Test
    fun a_connected_listener_sends_what_it_read_and_nothing_when_it_could_not_read() {
        val list = listOf(notif())
        assertEquals(list, notificationsToSend(true, bound = true, choicesReadable = true) { list })
        assertNull(notificationsToSend(true, bound = true, choicesReadable = true) { null })
    }

    @Test
    fun unreadable_choices_send_the_empty_set_once_the_listener_has_connected() {
        assertEquals(
            emptyList<NotifWire>(),
            notificationsToSend(everConnected = true, bound = true, choicesReadable = false, read = none),
        )
    }

    @Test
    fun the_app_list_is_built_without_any_notification_listener() {
        val out = nextAppList(
            current = emptyList(), stale = true, seen = emptyMap(), blocked = setOf("a.game"),
            launcher = { listOf("a.mail" to "Mail") }, self = "dev.self",
        )
        assertEquals(
            listOf(ForwardingAppWire("a.game", "a.game", false, false), ForwardingAppWire("a.mail", "Mail", true, true)),
            out,
        )
    }

    @Test
    fun a_changed_choice_updates_the_list_without_asking_the_system_and_no_change_returns_null() {
        val current = listOf(ForwardingAppWire("a.mail", "Mail", true, true), ForwardingAppWire("a.chat", "Chat", true, true))
        val flipped = nextAppList(current, stale = false, seen = emptyMap(), blocked = setOf("a.chat"), launcher = { error("not asked") }, self = "dev.self")
        assertEquals(listOf(ForwardingAppWire("a.mail", "Mail", true, true), ForwardingAppWire("a.chat", "Chat", false, true)), flipped)
        assertNull(nextAppList(current, stale = false, seen = mapOf("a.mail" to "Mail"), blocked = emptySet(), launcher = { error("not asked") }, self = "dev.self"))
    }
}
