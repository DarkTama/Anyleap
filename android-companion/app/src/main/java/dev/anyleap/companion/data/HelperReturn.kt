package dev.anyleap.companion.data

import java.security.MessageDigest

/*
 * When the phone helper may return by itself (SPEC-45 §4.2). Nothing here has a clock, a thread or
 * an Android call of its own.
 */

/** How long after the setting went to 0 it is judged: the network may be reported gone later. */
const val VERDICT_MS = 3_000L
/** A 0 so soon after our own 1 is Android refusing the network. */
private const val REFUSAL_MS = 10_000L
private const val FIRST_PAUSE_MS = 2_000L
private const val LONGEST_PAUSE_MS = 600_000L

data class ReturnFacts(
    val record: Boolean, val rightHeld: Boolean, val startByItself: Boolean,
    val developerOptions: Boolean, val userTurnedOff: Boolean,
    val wifi: Boolean, val wifiDebugging: Boolean, val network: String?, val known: Set<String>,
    val pairedKeyRefused: Boolean,
)

/** Why no return is tried; the first that applies is the one said. */
enum class Hold { NotSetUp, SwitchedOff, DeveloperOptionsOff, UserTurnedOff, NoWifi, UnknownNetwork, NoRight, SetUpAgain }

/** What a change of the Wireless debugging setting means. */
enum class Verdict { UserTurnedOff, UserTurnedOn, NetworkRefused }

/**
 * Null: a return may be tried now. The network and the right only matter while Wireless debugging is
 * off: only the write raises Android's question, and only it needs the right.
 */
fun holdOf(facts: ReturnFacts): Hold? = Hold.entries.firstOrNull { holds(it, facts) }

fun holds(hold: Hold, facts: ReturnFacts): Boolean = with(facts) {
    when (hold) {
        Hold.NotSetUp -> !record
        Hold.SwitchedOff -> !startByItself
        Hold.DeveloperOptionsOff -> !developerOptions
        Hold.UserTurnedOff -> userTurnedOff
        Hold.NoWifi -> !wifi
        Hold.UnknownNetwork -> !wifiDebugging && (network == null || network !in known)
        Hold.NoRight -> !wifiDebugging && !rightHeld
        Hold.SetUpAgain -> pairedKeyRefused
    }
}

/** 2 s, doubled for each failure in a row, at most 10 min. */
fun pauseMs(failures: Int): Long =
    (FIRST_PAUSE_MS shl (failures - 1).coerceIn(0, 20)).coerceAtMost(LONGEST_PAUSE_MS)

/**
 * A Wi-Fi network as it can be told without the location permission: by its router, address range
 * and domain. Null without an IPv4 router. A hash: it is stored and compared, never shown.
 */
fun networkId(gateways: List<String>, prefixes: List<String>, domains: String?): String? {
    val routers = gateways.filter { '.' in it && ':' !in it }.sorted()
    if (routers.isEmpty()) return null
    val ranges = prefixes.filter { ':' !in it }.sorted()
    val text = listOf(routers.joinToString(","), ranges.joinToString(","), domains.orEmpty()).joinToString("\n")
    return MessageDigest.getInstance("SHA-256").digest(text.toByteArray()).toHex()
}

/** Whether a network is the LAN itself: a VPN over Wi-Fi is not, whatever it says it carries. */
fun isOwnWifi(wifi: Boolean, notVpn: Boolean): Boolean = wifi && notVpn

/** Tells the user's hand on the Wireless debugging switch from Android's and from our own. */
class WifiDebuggingWatch {
    /** Our last write, until its change is seen or another one comes. */
    private var mine: Boolean? = null
    private var mineAt = 0L
    /** When we last wrote 1; null once we wrote 0. */
    private var onAt: Long? = null
    private var off: Off? = null
    private var turnedOn = false

    private class Off(val network: String, val atMs: Long, val afterOurOn: Boolean)

    @Synchronized
    fun ours(on: Boolean, nowMs: Long) {
        mine = on
        mineAt = nowMs
        onAt = nowMs.takeIf { on }
    }

    /** Our last write failed or changed nothing: no change is ours. */
    @Synchronized
    fun forget() {
        mine = null
    }

    /** False for the change of our own write. */
    @Synchronized
    fun changed(on: Boolean, network: String?, nowMs: Long): Boolean {
        val own = mine == on && nowMs - mineAt < REFUSAL_MS
        off = null
        turnedOn = false
        // Kept for a second report of the same write: off and on may be read as two of the on.
        if (own) return false
        mine = null
        if (on) {
            turnedOn = true
        } else if (network != null) {
            off = Off(network, nowMs, onAt?.let { nowMs - it < REFUSAL_MS } == true)
        }
        return true
    }

    /** Whether a change still waits to be judged. */
    val pending: Boolean
        @Synchronized get() = off != null

    /** Wi-Fi went away: what was switched off with it was not the user. */
    @Synchronized
    fun lost() {
        off = null
    }

    /** Each verdict is given once. [network] is the one there is now. */
    @Synchronized
    fun verdict(network: String?, nowMs: Long): Verdict? {
        if (turnedOn) {
            turnedOn = false
            return Verdict.UserTurnedOn
        }
        val seen = off ?: return null
        if (nowMs - seen.atMs < VERDICT_MS) return null
        off = null
        return when {
            network != seen.network -> null
            seen.afterOurOn -> Verdict.NetworkRefused
            else -> Verdict.UserTurnedOff
        }
    }
}
