package dev.anyleap.companion.shell

import dev.anyleap.companion.data.AppShare
import dev.anyleap.companion.data.CpuSampler
import dev.anyleap.companion.data.FLEX_PAUSED_JSON
import dev.anyleap.companion.data.HomeAction
import dev.anyleap.companion.data.MAX_PIDS_PER_APP
import dev.anyleap.companion.data.MAX_STAT_PIDS
import dev.anyleap.companion.data.PhonePower
import dev.anyleap.companion.data.SlowFigures
import dev.anyleap.companion.data.amFailed
import dev.anyleap.companion.data.anyflexInFront
import dev.anyleap.companion.data.anyleapPids
import dev.anyleap.companion.data.attributeGroups
import dev.anyleap.companion.data.battery
import dev.anyleap.companion.data.currentMa
import dev.anyleap.companion.data.flexErrorJson
import dev.anyleap.companion.data.flexLoadJson
import dev.anyleap.companion.data.flexTasksJson
import dev.anyleap.companion.data.groupCpu
import dev.anyleap.companion.data.homeCommand
import dev.anyleap.companion.data.meminfo
import dev.anyleap.companion.data.parseDisplayTasks
import dev.anyleap.companion.data.parsePs
import dev.anyleap.companion.data.parseTopApp
import dev.anyleap.companion.data.phonePower
import dev.anyleap.companion.data.planHome
import dev.anyleap.companion.data.pssMb
import dev.anyleap.companion.data.statJiffies
import dev.anyleap.companion.data.taskbarTasks
import dev.anyleap.companion.data.thermalStatus
import dev.anyleap.companion.data.totalAndIdle
import java.util.concurrent.atomic.AtomicBoolean

/** For all the phone does for one command; the Companion waits 10 s, the PC 15 s. */
const val FLEX_DO_MS = 6_000L
/** For a load with memory, which asks for one app after the other. */
const val FLEX_MEMORY_MS = 8_000L
private const val FRONT_WAIT_MS = 2_000L
private const val FRONT_STEP_MS = 150L
private const val MENU_KEY = 82

private const val GONE = "GONE"
private const val BUSY = "BUSY"

/**
 * The taskbar's and the load panel's commands for one Flex (SPEC-47 §2, §3), on the display the
 * helper found itself. Each answers with one line: JSON, `GONE` or `BUSY`. No lock is held while
 * a command of the phone runs, and each kind runs once at a time, so a slow one holds up neither
 * the pictures nor the input, and no more of its own kind pile up.
 */
class FlexApps(
    private val platform: MirrorPlatform,
    /** In milliseconds. */
    private val now: () -> Long,
    private val selfPid: Int,
    /** Whether the Flex is still there. */
    private val live: () -> Boolean,
) {
    private val listing = AtomicBoolean()
    private val loading = AtomicBoolean()
    private val acting = AtomicBoolean()

    /** Task and package of the last list answered: only these are switched to or closed. */
    @Volatile
    private var last: Map<Int, String> = emptyMap()

    private val cpu = CpuSampler()

    /** The commands of one request, together done by its deadline. */
    private inner class Budget(ms: Long) {
        private val until = now() + ms

        fun exec(vararg command: String): CommandResult = exec(command.toList())

        fun exec(command: List<String>): CommandResult {
            val left = until - now()
            return if (left <= 0) CommandResult(-1, "") else platform.run(command, minOf(left, COMMAND_MS))
        }

        /** What it printed; null: it did not work or was not in time. */
        fun output(vararg command: String): String? = exec(*command).takeIf { it.exit == 0 }?.output

        fun activities() = output("dumpsys", "activity", "activities")

        val over get() = now() >= until
    }

    private fun one(kind: AtomicBoolean, answer: () -> String): String {
        if (!kind.compareAndSet(false, true)) return BUSY
        return try {
            val said = answer()
            // Nothing is told of a Flex that has ended meanwhile.
            if (live()) said else GONE
        } finally {
            kind.set(false)
        }
    }

    fun tasks(display: Int): String = one(listing) {
        val dump = Budget(FLEX_DO_MS).activities()
        val found = dump?.let { parseDisplayTasks(it, display) }
        if (dump == null || found == null) return@one flexErrorJson("unavailable")
        val open = taskbarTasks(found)
        last = open.associate { it.task to it.packageName }
        flexTasksJson(open, parseTopApp(dump, display))
    }

    /** Null: [task] is as the last list had it, and on this display. Else the word for why not. */
    private fun changed(dump: String?, display: Int, task: Int, packageName: String): String? {
        val open = dump?.let { parseDisplayTasks(it, display) }?.let(::taskbarTasks) ?: return "failed"
        val current = open.firstOrNull { it.task == task } ?: return "gone"
        return if (current.packageName == packageName) null else "changed"
    }

    fun switch(display: Int, task: Int): String = one(acting) {
        val packageName = last[task] ?: return@one flexErrorJson("gone")
        val budget = Budget(FLEX_DO_MS)
        changed(budget.activities(), display, task, packageName)?.let { return@one flexErrorJson(it) }
        val done = budget.exec("am", "task", "focus", "$task")
        if (amFailed(done.exit, done.output)) flexErrorJson("failed") else "{}"
    }

    fun close(display: Int, task: Int): String = one(acting) {
        val packageName = last[task] ?: return@one flexErrorJson("gone")
        val budget = Budget(FLEX_DO_MS)
        changed(budget.activities(), display, task, packageName)?.let { return@one flexErrorJson(it) }
        val done = budget.exec("am", "stack", "remove", "$task")
        if (amFailed(done.exit, done.output)) return@one flexErrorJson("refused")
        // `am stack remove` reports success for a refused task too: only the list counts.
        val dump = budget.activities()
        val found = dump?.let { parseDisplayTasks(it, display) }
        if (dump == null || found == null) return@one flexErrorJson("failed")
        val open = taskbarTasks(found)
        last = open.associate { it.task to it.packageName }
        if (open.any { it.task == task && it.packageName == packageName }) {
            flexErrorJson("refused")
        } else {
            flexTasksJson(open, parseTopApp(dump, display))
        }
    }

    /** All apps: AnyFlex in front, seen there, and only then the menu key. [anyflex]: it is the home. */
    fun allApps(display: Int, anyflex: Boolean): String = one(acting) {
        if (!anyflex) return@one """{"opened":false}"""
        val budget = Budget(FLEX_DO_MS)
        val plan = budget.activities()?.let { planHome(it, display) } ?: HomeAction.Key
        if (plan == HomeAction.Key) return@one flexErrorJson("home")
        val brought = budget.exec(homeCommand(plan, display))
        if (amFailed(brought.exit, brought.output)) return@one flexErrorJson("home")
        val wait = now() + FRONT_WAIT_MS
        while (true) {
            val front = budget.activities()?.let { parseDisplayTasks(it, display) }
            if (front != null && anyflexInFront(front)) break
            if (now() >= wait || budget.over) return@one flexErrorJson("home")
            Thread.sleep(FRONT_STEP_MS)
        }
        val sent = budget.exec("input", "-d", "$display", "keyevent", "$MENU_KEY")
        if (amFailed(sent.exit, sent.output)) flexErrorJson("home") else """{"opened":true}"""
    }

    private fun Budget.power(): PhonePower = phonePower(
        output("dumpsys", "power").orEmpty(),
        output("dumpsys", "window", "policy").orEmpty(),
    )

    fun load(display: Int, memory: Boolean): String = one(loading) {
        val budget = Budget(if (memory) FLEX_MEMORY_MS else FLEX_DO_MS)
        // Locked, asleep or not known: nothing is read.
        if (budget.power() != PhonePower.Active) {
            cpu.forget()
            return@one FLEX_PAUSED_JSON
        }
        val tasks = budget.activities()?.let { parseDisplayTasks(it, display) }
        // Each app is measured once, whatever its number of tasks.
        val apps = tasks?.let(::taskbarTasks).orEmpty().distinctBy { it.packageName }

        val procs = budget.output("ps", "-A", "-o", "USER,UID,PID,NAME")?.let(::parsePs).orEmpty()
        val psOk = procs.isNotEmpty()
        val (groups, claimed) = attributeGroups(apps, procs)
        val own = anyleapPids(procs, selfPid, claimed)
        val pids = (groups.flatMap { it.second } + own).distinct()
        val stat = platform.read("/proc/stat")?.let(::totalAndIdle)
        val jiffies = if (pids.size > MAX_STAT_PIDS) {
            emptyMap()
        } else {
            // One that ended or cannot be read is only missing.
            pids.mapNotNull { pid -> platform.read("/proc/$pid/stat")?.let(::statJiffies)?.let { pid to it } }.toMap()
        }
        val (total, perPid) = cpu.sample(stat, procs.mapTo(HashSet()) { it.pid }, jiffies)

        val memoryOf = mutableMapOf<String, Double?>()
        var slow: SlowFigures? = null
        if (memory) {
            val (memoryTotal, memoryFree) = meminfo(platform.read("/proc/meminfo").orEmpty())
            val cell = battery(budget.output("dumpsys", "battery").orEmpty())
            val current = currentMa(platform.read("/sys/class/power_supply/battery/current_now").orEmpty())
            val thermal = thermalStatus(budget.output("dumpsys", "thermalservice").orEmpty())
            /* Null: unreadable, too many processes or out of time; never a part of the sum. */
            fun pss(group: List<Int>): Double? {
                if (!psOk) return null
                if (group.size > MAX_PIDS_PER_APP) return null
                return group.sumOf { pid ->
                    if (!live()) return null
                    budget.output("dumpsys", "meminfo", "$pid")?.let(::pssMb) ?: return null
                }
            }
            for ((packageName, group) in groups) memoryOf[packageName] = pss(group)
            slow = SlowFigures(
                memoryTotal, memoryFree, pss(own), cell.level, cell.status, current, cell.temperature, thermal,
            )
            // Locked while the apps were read: none of it is told.
            if (Budget(COMMAND_MS).power() != PhonePower.Active) {
                cpu.forget()
                return@one FLEX_PAUSED_JSON
            }
        }
        val shares = groups.map { (packageName, group) ->
            AppShare(packageName, groupCpu(group, psOk, total, perPid), memoryOf[packageName])
        }
        flexLoadJson(tasks != null, total, shares, groupCpu(own, psOk, total, perPid), slow)
    }
}
