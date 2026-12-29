package dev.anyleap.companion.data

/*
 * What a Flex costs the phone (SPEC-47 §3), read on the phone. Ported from `flex_load.rs`: the
 * same text gives the same figure on both ways. The answer holds what `build_load_sample` takes;
 * the PC does the sums. Null is unknown and never 0.
 */

/** Past one of these the figure is unknown, never a part of it. */
private const val MAX_PS_ROWS = 8192
const val MAX_STAT_PIDS = 400
const val MAX_PIDS_PER_APP = 32
/** 1 TB: no phone has more memory. */
private const val MAX_MEMORY_MB = 1024.0 * 1024.0
private val CURRENT_UA = 10_000L..20_000_000L
private const val COMPANION = "dev.anyleap.companion"

data class ProcEntry(val user: String, val uid: Int, val pid: Int, val name: String)

/** `ps -A -o USER,UID,PID,NAME`; empty: unread or past the limit. */
fun parsePs(text: String): List<ProcEntry> {
    val out = mutableListOf<ProcEntry>()
    for (line in text.lineSequence()) {
        val parts = words(line)
        if (parts.size < 4) continue
        val uid = parts[1].toIntOrNull() ?: continue
        val pid = parts[2].toIntOrNull() ?: continue
        out.add(ProcEntry(parts[0], uid, pid, parts[3]))
        if (out.size > MAX_PS_ROWS) return emptyList()
    }
    return out
}

private fun isIsolated(p: ProcEntry) = p.uid % 100_000 in 90_000..99_999 || "_i" in p.user

private fun isSharedSystemUid(uid: Int) = uid % 100_000 < 10_000

private fun ofPackage(name: String, packageName: String) = name == packageName || name.startsWith("$packageName:")

/** The processes of one app in Flex; the rules are those of `attribute_app_pids`. */
fun appPids(packageName: String, uid: Int?, processName: String?, procs: List<ProcEntry>): List<Int> = when {
    uid != null && isSharedSystemUid(uid) -> procs.filter { it.uid == uid && it.name == (processName ?: packageName) }
    uid != null -> procs.filter {
        it.uid == uid || isIsolated(it) && it.uid / 100_000 == uid / 100_000 && ofPackage(it.name, packageName)
    }
    else -> procs.filter { ofPackage(it.name, packageName) }
}.map { it.pid }.distinct().sorted()

/** Each listed app's processes, each process to one app only, and all that are taken. */
fun attributeGroups(tasks: List<ParsedTask>, procs: List<ProcEntry>): Pair<List<Pair<String, List<Int>>>, Set<Int>> {
    val claimed = mutableSetOf<Int>()
    val groups = tasks.map { task ->
        task.packageName to appPids(task.packageName, task.uid, task.processName, procs).filter { claimed.add(it) }
    }
    return groups to claimed
}

/** AnyLeap itself: the Companion, the mirror servers and the helper ([selfPid]). */
fun anyleapPids(procs: List<ProcEntry>, selfPid: Int, claimed: Set<Int>): List<Int> {
    val uid = procs.firstOrNull { it.name == COMPANION && !isSharedSystemUid(it.uid) }?.uid
    val servers = procs.filter { it.uid == SHELL_UID && it.name == SERVER_PROCESS }.take(MAX_PIDS_PER_APP).map { it.pid }
    val helper = listOfNotNull(selfPid.takeIf { it > 0 })
    return (appPids(COMPANION, uid, null, procs) + servers + helper).filter { it !in claimed }.distinct().sorted()
}

/** `utime + stime` of `/proc/<pid>/stat`, whatever its name holds. */
fun statJiffies(text: String): Long? {
    val close = text.lastIndexOf(')')
    if (close < 0) return null
    // After `) `, 0 is the state, so utime is 11 and stime 12.
    val fields = words(text.substring(close + 1))
    val user = fields.getOrNull(11)?.toLongOrNull() ?: return null
    val system = fields.getOrNull(12)?.toLongOrNull() ?: return null
    return user + system
}

/** Total and idle jiffies of all cores, from `/proc/stat`. */
fun totalAndIdle(text: String): Pair<Long, Long>? {
    val line = text.lineSequence().firstOrNull { it.startsWith("cpu ") } ?: return null
    val values = words(line).drop(1).map { it.toLongOrNull() ?: return null }
    if (values.size < 4) return null
    val total = values.sum()
    return if (total > 0) total to values[3] + values.getOrElse(4) { 0L } else null
}

/** The last reading, against which the next one gives a share of all cores. */
class CpuSampler {
    private class Base(val total: Long, val idle: Long, val byPid: Map<Int, Long>, val ran: Set<Int>)

    private var base: Base? = null

    /** Readings from before a pause are no baseline for the one after it. */
    fun forget() {
        base = null
    }

    /**
     * The phone's share and each read pid's. [running]: the pids of this reading's `ps`. One
     * that was not running at the last reading counts from 0; one in [jiffies] with null as its
     * answer has no earlier reading; one that is not in [jiffies] could not be read.
     */
    fun sample(
        totalAndIdle: Pair<Long, Long>?,
        running: Set<Int>,
        jiffies: Map<Int, Long>,
    ): Pair<Double?, Map<Int, Double?>> {
        val (total, idle) = totalAndIdle ?: return null to emptyMap()
        val before = base
        base = Base(total, idle, jiffies, running)
        if (before == null) return null to emptyMap()
        val delta = total - before.total
        if (delta <= 0) return null to emptyMap()
        fun share(used: Long) = (used.toDouble() / delta.toDouble() * 100.0).coerceIn(0.0, 100.0)
        val perPid = jiffies.mapValues { (pid, now) ->
            // An empty list is an unread one: nothing is new against it.
            val old = before.byPid[pid] ?: if (before.ran.isNotEmpty() && pid !in before.ran) 0L else null
            if (old == null || now < old) null else share(now - old)
        }
        return share((delta - (idle - before.idle).coerceAtLeast(0)).coerceAtLeast(0)) to perPid
    }
}

/** One app's share. A pid with no entry in [perPid] ended or was unreadable: only it is missing. */
fun groupCpu(pids: List<Int>, psOk: Boolean, total: Double?, perPid: Map<Int, Double?>): Double? {
    if (!psOk || total == null) return null
    if (pids.isEmpty()) return 0.0
    val read = pids.filter { it in perPid }
    if (read.isEmpty()) return null
    return read.sumOf { perPid[it] ?: return null }
}

private fun plausibleMb(mb: Double): Double? = mb.takeIf { it >= 0.0 && it <= MAX_MEMORY_MB }

/** Total and available memory in MB, from `/proc/meminfo`. */
fun meminfo(text: String): Pair<Double?, Double?> {
    fun mb(key: String): Double? = text.lineSequence().firstOrNull { it.startsWith(key) }
        ?.let { words(it).getOrNull(1)?.toDoubleOrNull() }
        ?.let { plausibleMb(it / 1024.0) }
        ?.takeIf { it > 0.0 }
    return mb("MemTotal:") to mb("MemAvailable:")
}

/** `TOTAL PSS` in MB, from `dumpsys meminfo <pid>`. */
fun pssMb(text: String): Double? {
    fun mb(kb: String) = kb.replace(",", "").toDoubleOrNull()?.let { it / 1024.0 }
    for (line in text.lineSequence()) {
        val trimmed = line.trim()
        if (trimmed.startsWith("TOTAL PSS:")) {
            return words(trimmed.removePrefix("TOTAL PSS:")).firstOrNull()?.let(::mb)?.let(::plausibleMb)
        }
        if (trimmed.startsWith("TOTAL ")) {
            // The older form: `TOTAL <pss> <private dirty> ...`.
            val first = words(trimmed.removePrefix("TOTAL ")).firstOrNull()?.let(::mb)
            if (first != null) return plausibleMb(first)
        }
    }
    return null
}

class Battery(val level: Int?, val status: String?, val temperature: Double?)

/** `dumpsys battery`; the states are those of `BatteryManager`. */
fun battery(text: String): Battery {
    var level: Int? = null
    var status: String? = null
    var temperature: Double? = null
    for (line in text.lineSequence()) {
        val trimmed = line.trim()
        when {
            trimmed.startsWith("level:") ->
                level = trimmed.removePrefix("level:").trim().toIntOrNull()?.takeIf { it in 0..100 }
            trimmed.startsWith("status:") -> status = when (trimmed.removePrefix("status:").trim()) {
                "2" -> "charging"
                "3" -> "discharging"
                "5" -> "full"
                else -> null
            }
            trimmed.startsWith("temperature:") -> temperature = trimmed.removePrefix("temperature:").trim()
                .toDoubleOrNull()?.let { it / 10.0 }?.takeIf { it >= -40.0 && it <= 150.0 }
        }
    }
    return Battery(level, status, temperature)
}

/** `current_now`, documented in microamps; the unit is never guessed. */
fun currentMa(text: String): Int? {
    val raw = text.trim().lineSequence().firstOrNull()?.trim()?.toLongOrNull() ?: return null
    val ua = kotlin.math.abs(raw)
    return if (ua in CURRENT_UA) (ua / 1000).toInt() else null
}

private val THERMAL = listOf("normal", "light", "moderate", "severe", "critical", "emergency", "shutdown")

fun thermalStatus(text: String): String? {
    for (line in text.lineSequence()) {
        val trimmed = line.trim()
        val value = when {
            trimmed.startsWith("Thermal Status:") -> trimmed.removePrefix("Thermal Status:")
            trimmed.startsWith("mStatus=") -> trimmed.removePrefix("mStatus=")
            else -> continue
        }
        val code = value.trim().toUIntOrNull() ?: continue
        return THERMAL.getOrNull(code.toInt())
    }
    return null
}

class AppShare(val packageName: String, val cpu: Double?, val memoryMb: Double? = null)

/** What is read only every so often; null where it could not be read. */
class SlowFigures(
    val memoryTotalMb: Double?,
    val memoryFreeMb: Double?,
    val anyleapMemoryMb: Double?,
    val batteryLevel: Int?,
    val batteryStatus: String?,
    val batteryMa: Int?,
    val temperature: Double?,
    val thermal: String?,
)

const val FLEX_PAUSED_JSON = """{"paused":true}"""

/** [slow]: null on a reading without memory, and then no app carries one. */
fun flexLoadJson(
    tasksKnown: Boolean,
    cpuTotal: Double?,
    apps: List<AppShare>,
    anyleapCpu: Double?,
    slow: SlowFigures?,
): String {
    fun text(word: String?) = if (word == null) "null" else "\"$word\""
    val list = apps.joinToString(",") {
        val memory = if (slow == null) "" else ",\"mem\":${it.memoryMb}"
        """{"package":"${it.packageName}","cpu":${it.cpu}$memory}"""
    }
    val rest = slow?.run {
        ""","slow":{"memTotal":$memoryTotalMb,"memFree":$memoryFreeMb,"anyleapMem":$anyleapMemoryMb,""" +
            """"batteryLevel":$batteryLevel,"batteryStatus":${text(batteryStatus)},"batteryMa":$batteryMa,""" +
            """"temp":$temperature,"thermal":${text(thermal)}}"""
    } ?: ""
    return """{"tasksKnown":$tasksKnown,"cpuTotal":$cpuTotal,"apps":[$list],"anyleapCpu":$anyleapCpu$rest}"""
}
