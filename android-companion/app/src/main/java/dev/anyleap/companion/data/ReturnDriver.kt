package dev.anyleap.companion.data

/*
 * What drives the helper's return (SPEC-45 §4.2), without Android: what was heard goes in, and it
 * says when to look again and when a try runs.
 */

/** How much later than [VERDICT_MS] the verdict is asked for. */
private const val JUDGE_SLACK_MS = 100L

/** What the driver asks of the set-up and the phone. */
interface Returns {
    fun wifiDebugging(): Boolean

    /** False when the change of the setting is the Companion's own. */
    fun changed(): Boolean
    fun judge()

    /** An unattended return; true when the helper is Ready. */
    fun restart(): Boolean

    /** Whether the last return failed. */
    fun failed(): Boolean
    fun refreshKey()
}

class ReturnDriver(private val setup: Returns, paired: () -> Boolean, private val clock: () -> Long) {
    private val schedule = ReturnSchedule(paired)
    private var judgeAtMs: Long? = null
    private var running = false
    private var ready = false

    /** A helper that came by our own try is not looked at again for having come. */
    @Synchronized
    fun wake(wake: Wake) {
        if (wake == Wake.Ready && (running || ready)) return
        schedule.wake(wake, clock())
    }

    @Synchronized
    fun screenOff() = schedule.screenOff(clock())

    /** The Wireless debugging setting changed; the wake it is worth, null for our own write. */
    fun settingChanged(): Wake? {
        if (!setup.changed()) return null
        val on = setup.wifiDebugging()
        setup.judge() // a 1 by hand counts at once
        // A 0 is judged a moment later: the network may be reported gone after it.
        synchronized(this) { judgeAtMs = clock() + VERDICT_MS + JUDGE_SLACK_MS }
        return if (on) Wake.SwitchedOn else Wake.Setting
    }

    /** When [take] has something to do next; null while only a wake can bring it. */
    @Synchronized
    fun nextAtMs(): Long? = listOfNotNull(schedule.dueAtMs, judgeAtMs).minOrNull()

    /** Judges what is due. True: a try is due, call [attempt], on any thread. */
    fun take(): Boolean {
        if (synchronized(this) { judgeAtMs?.let { clock() >= it } == true }) {
            synchronized(this) { judgeAtMs = null }
            setup.judge()
            wake(Wake.Judged)
        }
        return synchronized(this) { schedule.take(clock()).also { if (it) running = true } }
    }

    fun attempt() {
        var outcome = Outcome.Failed
        try {
            outcome = when {
                setup.restart() -> Outcome.Ready
                setup.failed() -> Outcome.Failed
                else -> Outcome.Idle
            }
            // After a failure the pause holds for every visit.
            if (outcome != Outcome.Failed) setup.refreshKey()
        } finally {
            synchronized(this) {
                running = false
                ready = outcome == Outcome.Ready
                schedule.done(outcome, clock())
            }
        }
    }
}
