package dev.anyleap.companion.ui

import dev.anyleap.companion.ui.apps.forwardingSummary
import dev.anyleap.companion.ui.apps.matching
import org.junit.Assert.assertEquals
import org.junit.Test
import uniffi.anyleap_proto.ForwardingAppWire

class ForwardedAppsModelTest {
    private fun app(label: String, name: String = "p.${label.lowercase()}") = ForwardingAppWire(name, label, true, true)

    @Test
    fun the_summary_says_how_many_apps_stay_on_the_phone() {
        assertEquals("All apps", forwardingSummary(emptySet()))
        assertEquals("All apps except 1", forwardingSummary(setOf("a")))
        assertEquals("All apps except 2", forwardingSummary(setOf("a", "b")))
        assertEquals("Nothing is sent. Your choices could not be read.", forwardingSummary(null))
    }

    @Test
    fun search_ignores_case_and_surrounding_spaces() {
        val apps = listOf(app("Bank app"), app("Calendar"), app("Work chat"))
        assertEquals(listOf("Bank app"), matching(apps, "  BANK ").map { it.label })
        assertEquals(listOf("Calendar", "Work chat"), matching(apps, "a").map { it.label }.filter { it != "Bank app" })
        assertEquals(apps, matching(apps, ""))
        assertEquals(apps, matching(apps, "   "))
        assertEquals(emptyList<ForwardingAppWire>(), matching(apps, "zzz"))
    }

    @Test
    fun search_matches_the_label_only_not_the_package() {
        val apps = listOf(app("Mail", "com.example.secret"))
        assertEquals(emptyList<ForwardingAppWire>(), matching(apps, "secret"))
        assertEquals(apps, matching(apps, "mai"))
    }
}
