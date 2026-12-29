package dev.anyleap.companion.data

/*
 * When the next try of the helper's return is due (SPEC-45 §4.2). The times are passed in, from a
 * clock that goes on while the phone sleeps.
 */

/** What can change whether a return is needed or allowed. */
enum class Wake { Start, Network, Setting, Judged, Ready, ScreenOn, Switch, SwitchedOn, Tap }

/** How a try ended: the helper runs, it did not work, or it is not to be tried now. */
enum class Outcome { Ready, Failed, Idle }

/** Several wakes within this time are one. */
private const val GATHER_MS = 1_000L
/** Often enough that the helper's hour unused never runs out. */
private const val LOOK_MS = 15 * 60_000L
/** While held: nothing is written, and the daily use of the key has its turn. */
private const val HELD_MS = 24 * 60 * 60_000L
private const val LONG_DARK_MS = 10 * 60_000L

/** [paired]: without a paired PC nothing is tried. */
class ReturnSchedule(private val paired: () -> Boolean) {
    var dueAtMs: Long? = null
        private set
    private var failures = 0
    private var running = false
    private var wokenAt: Long? = null
    private var darkSince: Long? = null

    fun wake(wake: Wake, nowMs: Long) {
        if (!paired()) return
        val longDark = wake == Wake.ScreenOn && darkSince?.let { nowMs - it > LONG_DARK_MS } == true
        if (wake == Wake.ScreenOn) darkSince = null
        if (longDark || wake == Wake.Network || wake == Wake.Switch || wake == Wake.SwitchedOn || wake == Wake.Tap) {
            if (failures > 0) dueAtMs = null
            failures = 0
        }
        if (running) {
            wokenAt = wokenAt ?: nowMs
        } else if (failures == 0) {
            dueAtMs = sooner(dueAtMs, nowMs + GATHER_MS)
        }
    }

    fun screenOff(nowMs: Long) {
        darkSince = nowMs
    }

    /** Whether a try is due; it then runs until [done]. */
    fun take(nowMs: Long): Boolean {
        val due = dueAtMs ?: return false
        if (!paired() || nowMs < due) return false
        dueAtMs = null
        wokenAt = null
        running = true
        return true
    }

    fun done(outcome: Outcome, nowMs: Long) {
        running = false
        failures = if (outcome == Outcome.Failed) failures + 1 else 0
        val next = nowMs + when (outcome) {
            Outcome.Ready -> LOOK_MS
            Outcome.Failed -> pauseMs(failures)
            Outcome.Idle -> HELD_MS
        }
        dueAtMs = wokenAt?.takeIf { outcome != Outcome.Failed }?.let { sooner(next, it + GATHER_MS) } ?: next
        wokenAt = null
    }

    private fun sooner(a: Long?, b: Long) = if (a == null) b else minOf(a, b)
}

/** What is sent to the PCs now; null while the Companion's own visit must not show, or nothing changed. */
fun <T> stateForPcs(state: T, sent: T?, veiled: Boolean): T? = state.takeIf { !veiled && it != sent }

/** The wake a look after an ended stream is worth: a helper that died is started again at once. */
fun wakeForLookAgain(before: HelperState, after: HelperState): Wake? =
    if (before == HelperState.Ready && after == HelperState.Stopped) Wake.Start else null
