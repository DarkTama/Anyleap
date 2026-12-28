package dev.anyleap.companion.platform

import android.content.ComponentName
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
    // Only an app with a launcher entry has an icon the PC can ask for.
    val launchable = launcher.mapTo(HashSet()) { it.first }
    return labels.entries
        .filter { it.key != self }
        .map { (name, label) -> ForwardingAppWire(name, label?.takeIf { it.isNotBlank() } ?: name, name !in blocked, launcher = name in launchable) }
        .sortedWith(compareBy({ it.label.lowercase() }, { it.`package` }))
}

/**
 * The list to send now, or null when it is as the PCs have it. The system is asked for the
 * launcher apps only when [stale] or when something unlisted turns up; a changed choice alone only
 * flips flags. Needs no notification listener: [seen] is just empty without one.
 */
fun nextAppList(
    current: List<ForwardingAppWire>,
    stale: Boolean,
    seen: Map<String, String?>,
    blocked: Set<String>,
    launcher: () -> List<Pair<String, String>>,
    self: String,
): List<ForwardingAppWire>? {
    val listed = current.mapTo(HashSet()) { it.`package` }
    val next = if (stale || seen.keys.any { it !in listed } || blocked.any { it !in listed }) {
        appList(launcher(), seen, blocked, self)
    } else {
        current.map { it.copy(forwarded = it.`package` !in blocked) }
    }
    return next.takeIf { it != current }
}

/** A launcher activity found on the phone. [component] is the flattened component name. */
data class LauncherEntry(val packageName: String, val component: String, val label: String)

@Suppress("DEPRECATION")
fun launcherEntries(context: Context): List<LauncherEntry> {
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
    return found.map { info ->
        val component = ComponentName(info.activityInfo.packageName, info.activityInfo.name).flattenToString()
        LauncherEntry(info.activityInfo.packageName, component, info.loadLabel(pm).toString())
    }
}

fun launcherApps(context: Context): List<Pair<String, String>> =
    launcherEntries(context).map { it.packageName to it.label }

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
        val blocked = store.blocked.value
        val snapshot = CompanionNotificationListener.snapshot(store::isForwarded, blocked != null)
        snapshot.items?.let { link.setNotifications(it) }
        // Without readable choices there is no list either.
        if (blocked == null) return
        // Cleared before the read: a refresh requested meanwhile is kept for the next round.
        val wasStale = stale
        stale = false
        val next = nextAppList(mutableApps.value, wasStale, snapshot.seen, blocked, { launcherApps(context) }, context.packageName)
        if (next != null) {
            mutableApps.value = next
            link.setForwardingApps(next)
        }
    }
}
