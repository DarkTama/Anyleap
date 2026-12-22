package dev.anyleap.companion.platform

import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import dev.anyleap.companion.data.ForwardingStore
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import uniffi.anyleap_proto.ForwardingAppWire

/**
 * What the forwarding screens list: launcher apps, apps with an active notification and apps that
 * are turned off (so a block can always be undone), without this app. By name, ignoring case.
 */
fun appList(
    launcher: List<Pair<String, String>>,
    seen: Map<String, String?>,
    blocked: Set<String>,
    self: String,
): List<ForwardingAppWire> {
    val labels = LinkedHashMap<String, String?>()
    // The launcher's name wins; a name read from a notification fills the rest.
    seen.forEach { (name, label) -> labels[name] = label }
    launcher.forEach { (name, label) -> labels[name] = label }
    blocked.forEach { labels.putIfAbsent(it, null) }
    return labels.entries
        .filter { it.key != self }
        .map { (name, label) -> ForwardingAppWire(name, label?.takeIf { it.isNotBlank() } ?: name, name !in blocked) }
        .sortedWith(compareBy({ it.label.lowercase() }, { it.`package` }))
}

@Suppress("DEPRECATION")
private fun launcherApps(context: Context): List<Pair<String, String>> {
    val pm = context.packageManager
    val intent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
    // The `<queries>` entry for launcher apps is what makes these visible.
    val found = runCatching {
        if (Build.VERSION.SDK_INT >= 33) {
            pm.queryIntentActivities(intent, PackageManager.ResolveInfoFlags.of(0))
        } else {
            pm.queryIntentActivities(intent, 0)
        }
    }.getOrNull() ?: return emptyList()
    return found.map { it.activityInfo.packageName to it.loadLabel(pm).toString() }
}

/**
 * Keeps the PCs' notifications and app list in step with the user's choices. [sync] runs on one
 * collector, so it never overlaps itself. Logs counts only.
 */
class Forwarding(
    private val context: Context,
    private val store: ForwardingStore,
    private val link: Link,
) {
    private val mutableApps = MutableStateFlow<List<ForwardingAppWire>>(emptyList())

    /** The list last sent to the PCs, for the app screen. */
    val apps: StateFlow<List<ForwardingAppWire>> = mutableApps

    @Volatile private var stale = true

    /** Reads the installed apps again at the next [sync]: a PC came online, or the app screen opened. */
    fun requestRefresh() {
        stale = true
        CompanionNotificationListener.requestSnapshot()
    }

    /** Not for the main thread. */
    fun sync() {
        val snapshot = CompanionNotificationListener.snapshot(store::isForwarded)
        // Unreadable choices forward nothing: the empty set is what the PCs get.
        snapshot?.let { link.setNotifications(it.items) }
        val blocked = store.blocked.value ?: return
        val current = mutableApps.value
        val listed = current.mapTo(HashSet()) { it.`package` }
        val next = if (stale || snapshot?.seen?.keys?.any { it !in listed } == true || blocked.any { it !in listed }) {
            stale = false
            appList(launcherApps(context), snapshot?.seen.orEmpty(), blocked, context.packageName)
        } else {
            // Only a choice changed: no need to ask the system again.
            current.map { it.copy(forwarded = it.`package` !in blocked) }
        }
        if (next != current) {
            mutableApps.value = next
            link.setForwardingApps(next)
        }
    }
}
