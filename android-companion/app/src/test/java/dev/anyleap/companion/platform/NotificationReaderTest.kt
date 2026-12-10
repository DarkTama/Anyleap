package dev.anyleap.companion.platform

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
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
}
