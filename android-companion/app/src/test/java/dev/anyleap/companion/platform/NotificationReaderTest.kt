package dev.anyleap.companion.platform

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class NotificationReaderTest {
    private fun action(contextual: Boolean = false, freeForm: Boolean = true, sendable: Boolean = true) =
        ActionShape(contextual, freeForm, sendable)

    @Test
    fun reply_action_is_the_first_free_form_one_that_is_not_a_suggestion() {
        val actions = listOf(
            action(freeForm = false),
            action(contextual = true),
            action(sendable = false),
            action(),
            action(),
        )
        assertEquals(3, replyActionIndex(actions))
        assertNull(replyActionIndex(actions.take(3)))
        assertNull(replyActionIndex(emptyList()))
    }

    @Test
    fun label_cache_looks_a_package_up_once() {
        var lookups = 0
        val labels = LabelCache { name -> lookups++; "Chat".takeIf { name == "com.example.chat" } }
        assertEquals("Chat", labels("com.example.chat"))
        assertEquals("Chat", labels("com.example.chat"))
        // A package that is not visible is remembered too.
        assertNull(labels("com.example.hidden"))
        assertNull(labels("com.example.hidden"))
        assertEquals(2, lookups)
    }

    @Test
    fun a_missing_extra_is_empty_not_the_word_null() {
        assertEquals("", extraText(null))
        assertEquals("Title", extraText(StringBuilder("Title")))
    }

    @Test
    fun a_line_without_a_person_is_the_phone_users_own() {
        assertEquals("Ana", senderName(hasPerson = true, personName = "Ana", userName = "Me"))
        // A person without a name stays unnamed: the Rust core names the chat.
        assertEquals("", senderName(hasPerson = true, personName = null, userName = "Me"))
        assertEquals("Me", senderName(hasPerson = false, personName = null, userName = "Me"))
        assertEquals("You", senderName(hasPerson = false, personName = null, userName = ""))
        assertEquals("You", senderName(hasPerson = false, personName = null, userName = null))
    }

    private fun own(
        personKey: String? = null,
        personName: CharSequence? = "Me",
        userKey: String? = null,
        userName: CharSequence? = "Me",
        hasPerson: Boolean = true,
    ) = isOwnLine(personKey, personName, userKey, userName, hasPerson)

    @Test
    fun a_line_with_no_person_is_own() = assertTrue(own(personName = null, hasPerson = false))

    @Test
    fun the_users_key_is_own() = assertTrue(own(personKey = "k", personName = "A", userKey = "k"))

    @Test
    fun another_key_with_the_same_name_is_not_own() {
        assertFalse(own(personKey = "a", userKey = "b"))
        // A key on one side only: the names do not decide.
        assertFalse(own(personKey = "a"))
        assertFalse(own(userKey = "b"))
    }

    // A fresh CharSequence: equal text, not the same object.
    @Test
    fun without_keys_the_same_name_is_own() = assertTrue(own(personName = StringBuilder("Me")))

    @Test
    fun without_keys_another_name_is_not_own() = assertFalse(own(personName = "Ana"))

    @Test
    fun empty_names_are_not_own() {
        assertFalse(own(personName = "", userName = ""))
        assertFalse(own(personName = null, userName = null))
    }
}
