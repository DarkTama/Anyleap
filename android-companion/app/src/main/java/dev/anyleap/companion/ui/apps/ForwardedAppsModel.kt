package dev.anyleap.companion.ui.apps

import uniffi.anyleap_proto.ForwardingAppWire

/** What the Home card says about the apps' choices. */
fun forwardingSummary(blocked: Set<String>?): String = when {
    blocked == null -> UNREADABLE
    blocked.isEmpty() -> "All apps"
    else -> "All apps except ${blocked.size}"
}

const val UNREADABLE = "Nothing is sent. Your choices could not be read."

/** Apps whose label contains the query, ignoring case and surrounding spaces. */
fun matching(apps: List<ForwardingAppWire>, query: String): List<ForwardingAppWire> {
    val needle = query.trim().lowercase()
    return if (needle.isEmpty()) apps else apps.filter { needle in it.label.lowercase() }
}
