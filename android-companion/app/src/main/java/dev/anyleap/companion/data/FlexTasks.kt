package dev.anyleap.companion.data

/*
 * The apps on a Flex display, read on the phone (SPEC-47 §2). Ported from `flex_adb.rs`,
 * `flex_home.rs` (`display_lines`) and `flex_orientation.rs` (`parse_top_app`): the same text
 * gives the same answer on both ways. Nothing of a dump leaves these functions but task numbers
 * and package names of the one display.
 */

/** One task standing directly on a display. */
data class ParsedTask(
    val task: Int,
    val packageName: String,
    val front: Boolean,
    val isAnyflex: Boolean = false,
    val isHome: Boolean = false,
    val processName: String? = null,
    val uid: Int? = null,
)

private val PACKAGE_NAME = Regex("""[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z][A-Za-z0-9_]*)+""")
private val SPACE = Regex("""\s+""")

/** A name an installed app can have; nothing else goes on into a command or an answer. */
fun isAppPackage(name: String): Boolean = name.length <= 255 && PACKAGE_NAME.matches(name)

internal fun words(text: String): List<String> = text.trim().split(SPACE).filter { it.isNotEmpty() }

private fun leadingDigits(text: String) = text.takeWhile { it in '0'..'9' }

/** The lines of the `Display #N` section of `dumpsys activity activities`; null: not listed. */
fun displayLines(dump: String, display: Int): List<String>? {
    var inside = false
    var listed = false
    val lines = mutableListOf<String>()
    for (line in dump.lineSequence()) {
        val rest = line.trimStart()
        if (rest.startsWith("Display #")) {
            inside = leadingDigits(rest.removePrefix("Display #")).toIntOrNull() == display
            listed = listed || inside
        } else if (line.isNotEmpty() && line[0] != ' ' && line[0] != '\t') {
            // The next part of the dump starts in column 0.
            inside = false
        } else if (inside) {
            lines.add(line)
        }
    }
    return if (listed) lines else null
}

private fun taskHeader(trimmed: String): Pair<Int, Boolean>? {
    val body = trimmed.removePrefix("* ")
    if (!body.startsWith("Task{")) return null
    val inner = body.removePrefix("Task{")
    val task = leadingDigits(inner.substringAfter('#', "")).toIntOrNull() ?: return null
    return task to ("type=home" in inner)
}

private class ActivityLine(val packageName: String, val component: String, val task: Int?, val finishing: Boolean)

private fun activityRecord(line: String): ActivityLine? {
    val after = line.substringAfter("ActivityRecord{", "")
    if (after.isEmpty()) return null
    var component: String? = null
    var task: Int? = null
    for (token in words(after)) {
        val clean = token.trimEnd('}')
        if (component == null) {
            if ('/' in clean && clean.substringAfter('/').isNotEmpty() && isAppPackage(clean.substringBefore('/'))) {
                component = clean
            }
        } else if (task == null && clean.startsWith("t")) {
            val id = clean.drop(1)
            if (id.isNotEmpty() && leadingDigits(id) == id) task = id.toIntOrNull()
        }
    }
    return component?.let { ActivityLine(it.substringBefore('/'), it, task, " f}" in after) }
}

/** `u0a332`, `u0_a332`, `u10i15` or a number. */
fun androidUid(tag: String): Int? {
    val clean = tag.trim().trimEnd('}')
    if (clean.isEmpty()) return null
    if (leadingDigits(clean) == clean) return clean.toIntOrNull()
    if (!clean.startsWith("u")) return null
    val userDigits = leadingDigits(clean.drop(1))
    val user = userDigits.toLongOrNull() ?: return null
    val suffix = clean.drop(1 + userDigits.length).trimStart('_')
    // Android prints appId 10000 + n as `a<n>` and isolated 99000 + n as `i<n>`.
    val base = when (suffix.firstOrNull()) {
        'a' -> 10_000L
        'i' -> 99_000L
        else -> return null
    }
    val appId = base + (suffix.drop(1).toLongOrNull()?.takeIf { it in 0L..100_000L } ?: return null)
    // Past the user's range it would read as another user's shared system uid.
    if (appId >= 100_000 || user > 20_000) return null
    return (user * 100_000 + appId).toInt()
}

private fun processRecord(trimmed: String): Pair<String, Int?>? {
    for (token in words(trimmed.substringAfter("ProcessRecord{", ""))) {
        if ('/' !in token) continue
        val left = token.substringBefore('/')
        val name = left.substringAfter(':').trim()
        if (name.isNotEmpty()) return name to androidUid(token.substringAfter('/'))
    }
    return null
}

/**
 * The direct root tasks of [display], top first. A task's number comes from its `Task{` line, its
 * package from its own `* Hist` line, never from a resumed line. Null: the display is not listed.
 */
fun parseDisplayTasks(dump: String, display: Int): List<ParsedTask>? {
    class Root(val task: Int, val isHome: Boolean, val isTop: Boolean) {
        var packageName: String? = null
        var isAnyflex = false
        var processName: String? = null
        var uid: Int? = null
    }

    val lines = displayLines(dump, display) ?: return null
    val indents = mutableListOf<Int>()
    val tasks = mutableListOf<ParsedTask>()
    var current: Root? = null
    var roots = 0
    fun flush() {
        val root = current ?: return
        current = null
        val packageName = root.packageName ?: return
        // Only the top root task can be in front, listed or not.
        tasks.add(
            ParsedTask(root.task, packageName, root.isTop, root.isAnyflex, root.isHome, root.processName, root.uid),
        )
    }
    for (line in lines) {
        val trimmed = line.trimStart()
        if (trimmed.isEmpty()) continue
        // A resumed line can name another display's app.
        if (trimmed.startsWith("ResumedActivity:") || trimmed.startsWith("topResumedActivity=") ||
            trimmed.startsWith("mResumedActivity:")
        ) {
            continue
        }
        val indent = line.takeWhile { it == ' ' || it == '\t' }.length
        val header = taskHeader(trimmed)
        if (header != null) {
            while (indents.isNotEmpty() && indents.last() >= indent) {
                indents.removeAt(indents.lastIndex)
                if (indents.isEmpty()) flush()
            }
            if (indents.isEmpty()) {
                current = Root(header.first, header.second, isTop = roots == 0)
                roots++
            }
            indents.add(indent)
            continue
        }
        // Only what belongs directly to the root task.
        val root = current
        if (indents.size != 1 || root == null) continue
        if (trimmed.startsWith("* Hist")) {
            val record = activityRecord(trimmed)
            if (record != null && !record.finishing && (record.task == null || record.task == root.task) &&
                root.packageName == null
            ) {
                root.packageName = record.packageName
                root.isAnyflex = record.component == FLEX_HOME_ACTIVITY
            }
        } else if (root.processName == null && "ProcessRecord{" in trimmed) {
            processRecord(trimmed)?.let { (name, uid) ->
                root.processName = name
                root.uid = uid
            }
        }
    }
    flush()
    return tasks
}

/** The PC refuses a longer list (`MAX_APPS` there). */
const val MAX_LISTED_TASKS = 64

/** What the taskbar lists: the open apps in the order opened, without AnyFlex and the launcher. */
fun taskbarTasks(tasks: List<ParsedTask>): List<ParsedTask> =
    tasks.filter { !it.isAnyflex && !it.isHome }.sortedBy { it.task }.take(MAX_LISTED_TASKS)

fun anyflexInFront(tasks: List<ParsedTask>): Boolean = tasks.firstOrNull { it.front }?.isAnyflex == true

/** The package on top of [display]; "": nothing there; null: the display is not listed. */
fun parseTopApp(dump: String, display: Int): String? {
    for (line in displayLines(dump, display) ?: return null) {
        val trimmed = line.trimStart()
        if (!trimmed.startsWith("* Hist") && !trimmed.startsWith("topResumedActivity=ActivityRecord{")) continue
        val name = words(trimmed.substringAfter("ActivityRecord{", ""))
            .firstOrNull { '/' in it }?.substringBefore('/')
        if (name != null && isAppPackage(name)) return name
    }
    return ""
}

/*
 * The answers. Built by hand: every text in them is a checked package name or a fixed word.
 */

fun flexTasksJson(tasks: List<ParsedTask>, top: String?): String {
    val list = tasks.joinToString(",") { """{"task":${it.task},"package":"${it.packageName}","front":${it.front}}""" }
    val onTop = if (top == null) "" else ",\"top\":\"$top\""
    return """{"tasks":[$list]$onTop}"""
}

/** [word]: `gone`, `changed`, `refused`, `failed`, `home` or `unavailable`. */
fun flexErrorJson(word: String): String = """{"error":"$word"}"""
