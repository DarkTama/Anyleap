package dev.anyleap.companion.platform

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test
import uniffi.anyleap_proto.ForwardingAppWire

class InstalledAppsTest {
    private fun app(package_: String, label: String, forwarded: Boolean, launcher: Boolean) =
        ForwardingAppWire(package_, label, forwarded, launcher)

    @Test
    fun the_list_is_launcher_apps_notifying_apps_and_blocked_apps() {
        val out = appList(
            launcher = listOf("a.mail" to "Mail", "a.chat" to "Chat"),
            seen = mapOf("a.chat" to "Chat", "a.hidden" to "Hidden"),
            blocked = setOf("a.game", "a.mail"),
            self = "dev.self",
        )
        assertEquals(
            listOf(
                // Blocked and no longer known: the package name stands in, so it can be turned on.
                app("a.game", "a.game", forwarded = false, launcher = false),
                app("a.chat", "Chat", forwarded = true, launcher = true),
                // Not a launcher app, but its label was read from its notification: no icon to ask for.
                app("a.hidden", "Hidden", forwarded = true, launcher = false),
                app("a.mail", "Mail", forwarded = false, launcher = true),
            ),
            out,
        )
    }

    @Test
    fun this_app_is_never_listed() {
        val out = appList(listOf("dev.self" to "AnyLeap"), mapOf("dev.self" to null), setOf("dev.self"), "dev.self")
        assertEquals(emptyList<ForwardingAppWire>(), out)
    }

    @Test
    fun a_missing_label_falls_back_to_the_package_and_sorting_ignores_case() {
        val out = appList(
            launcher = listOf("p.b" to "beta", "p.a" to "Alpha"),
            seen = mapOf("p.c" to null, "p.d" to ""),
            blocked = emptySet(),
            self = "dev.self",
        )
        assertEquals(listOf("Alpha", "beta", "p.c", "p.d"), out.map { it.label })
        assertFalse(out.any { !it.forwarded })
    }
}
