package dev.anyleap.companion.data

/**
 * How long a debugging connection may go unclaimed before it counts as foreign: the desktop
 * looks at its adb devices every 15 s (`HEALTH_CHECK_INTERVAL_MS`), plus 2 s.
 */
const val ADB_GRACE_MS = 17_000L

enum class DebugVerdict { Quiet, Info, Foreign }

/**
 * Is somebody other than a paired PC using debugging? Only judged while a paired PC is online:
 * without one, a PC that cannot say so over the link would look foreign.
 */
// ponytail: one PC claiming adb hides any further debugger; the phone cannot count connections.
class ForeignWatch(private val own: OwnAdb = OwnAdb()) {
    /** Since when the connection has been unclaimed; also identifies one occurrence. */
    var unclaimedSinceMs: Long? = null
        private set
    /** Whether the last look said Foreign. */
    private var warned = false

    fun update(notice: Boolean, onlinePcs: Int, claimed: Boolean, nowMs: Long): DebugVerdict {
        if (!notice || onlinePcs == 0 || claimed) {
            unclaimedSinceMs = null
            warned = false
            return if (notice && onlinePcs == 0) DebugVerdict.Info else DebugVerdict.Quiet
        }
        // The Companion's own connection restarts the grace; that time may still lie ahead. A warning
        // that is already up stays the same one.
        val since = if (warned) unclaimedSinceMs!! else maxOf(unclaimedSinceMs ?: nowMs, own.claimedUntil(nowMs))
        unclaimedSinceMs = since
        warned = nowMs - since >= ADB_GRACE_MS
        return if (warned) DebugVerdict.Foreign else DebugVerdict.Quiet
    }
}

/** The system's wireless debugging notice, as observed on the test phone. */
// ponytail: the USB notice has not been observed, so a USB debugger raises nothing.
fun isAdbNotice(packageName: String, channelId: String?, id: Int): Boolean =
    packageName == "android" && channelId == "DEVELOPER_IMPORTANT" && id == 62

/** Whether the notice goes away on disconnect is unproven; debugging being off settles it. */
fun noticeActive(posted: Boolean, usbEnabled: Boolean, wifiEnabled: Boolean): Boolean =
    posted && (usbEnabled || wifiEnabled)

/** What `dumpsys activity service` prints: the id the PC knows this phone by, nothing else. */
fun dumpLine(fingerprint: String): String = "anyleap-device-id=" + fingerprint.take(16)
