package dev.anyleap.companion.data

import java.text.Normalizer
import java.util.Locale

/** A launchable app shown in AnyFlex. [component] is the flattened Android component name. */
data class FlexApp(val component: String, val label: String)

/** State of the AnyFlex launcher surface. [selected] is a component name so it survives list and column changes. */
data class FlexState(
    val query: String = "",
    val sheetOpen: Boolean = false,
    val selected: String? = null,
    val tabFocus: Boolean = false,
)

enum class Direction { Left, Right, Up, Down }

enum class FlexKeyCode {
    Tab, Escape, Back, Backspace, Enter, Space, Menu,
    Left, Right, Up, Down, Other,
}

sealed interface FlexKeyAction {
    /** Pass the event through to Compose/Android (shortcuts, Back, or Enter/Space on a focused control). */
    data object PassThrough : FlexKeyAction

    /** Consume the event and apply [input] to [FlexState.on]. */
    data class Handle(val input: FlexInput) : FlexKeyAction

    /** Apply [input] on key-down and still pass the event through so focus moves. */
    data class PassAndHandle(val input: FlexInput) : FlexKeyAction
}

sealed interface FlexInput {
    data class Text(
        val text: String,
        val ctrl: Boolean = false,
        val alt: Boolean = false,
        val meta: Boolean = false,
    ) : FlexInput

    data object Backspace : FlexInput
    data object Escape : FlexInput
    data object Back : FlexInput
    data object Enter : FlexInput
    data object Tab : FlexInput
    data class Arrow(val direction: Direction) : FlexInput
    data object DismissSheet : FlexInput
    data object ToggleSheet : FlexInput
    data object OpenSheet : FlexInput
}

/** Next UI state and, when an app should be launched, its component name. */
data class FlexResult(val state: FlexState, val open: String? = null)

private val COMBINING_MARKS = Regex("\\p{M}+")

internal fun foldSearchText(text: String): String =
    Normalizer.normalize(text, Normalizer.Form.NFD)
        .replace(COMBINING_MARKS, "")
        .lowercase(Locale.ROOT)

internal fun dropLastCodePoint(text: String): String {
    if (text.isEmpty()) return text
    val last = text.codePointBefore(text.length)
    return text.substring(0, text.length - Character.charCount(last))
}

/** True when the sheet should be shown (explicitly open or showing search results). */
fun isSheetVisible(state: FlexState): Boolean = state.sheetOpen || state.query.isNotBlank()

/** Apps sorted by name ignoring case and accents. */
fun sortApps(apps: List<FlexApp>): List<FlexApp> =
    apps.sortedWith(compareBy({ foldSearchText(it.label) }, { it.component }))

/**
 * Matches apps by name, ignoring case and accents.
 * Names starting with the query come first, then word starts, then matches inside a word.
 */
fun searchApps(apps: List<FlexApp>, query: String): List<FlexApp> {
    val needle = foldSearchText(query.trim())
    if (needle.isEmpty()) return sortApps(apps)
    val ranked = ArrayList<Pair<Int, FlexApp>>()
    for (app in apps) {
        val hay = foldSearchText(app.label)
        val rank = matchRank(hay, needle) ?: continue
        ranked.add(rank to app)
    }
    return ranked
        .sortedWith(compareBy({ it.first }, { foldSearchText(it.second.label) }, { it.second.component }))
        .map { it.second }
}

private fun matchRank(hay: String, needle: String): Int? {
    if (hay.startsWith(needle)) return 0
    var idx = hay.indexOf(needle)
    while (idx >= 0) {
        if (idx > 0 && !hay[idx - 1].isLetterOrDigit()) return 1
        idx = hay.indexOf(needle, idx + 1)
    }
    return if (hay.contains(needle)) 2 else null
}

/** Installed favourites in stored order; favourites whose app is missing are omitted. */
fun favouriteApps(apps: List<FlexApp>, favourites: List<String>): List<FlexApp> {
    val byComponent = apps.associateBy { it.component }
    return favourites.mapNotNull { byComponent[it] }
}

/** Component currently highlighted in [visible]: the explicit selection if present, else the first search hit. */
fun effectiveSelection(state: FlexState, visible: List<FlexApp>): String? {
    if (state.selected != null && visible.any { it.component == state.selected }) {
        return state.selected
    }
    return if (state.query.isNotBlank()) visible.firstOrNull()?.component else null
}

private fun isPrintable(text: String): Boolean {
    if (text.isEmpty()) return false
    var i = 0
    while (i < text.length) {
        val cp = text.codePointAt(i)
        if (cp < 32 || cp == 0x7F || Character.isISOControl(cp)) return false
        i += Character.charCount(cp)
    }
    return true
}

/**
 * Routes a keyboard event based on whether Tab focus traversal is active.
 * After Tab (or Shift+Tab), Enter and Space go to the focused control; typing or arrows take them back.
 */
fun routeKey(
    key: FlexKeyCode,
    text: String,
    tabFocus: Boolean,
    ctrl: Boolean = false,
    alt: Boolean = false,
    meta: Boolean = false,
): FlexKeyAction {
    val hasModifier = ctrl || alt || meta
    return when (key) {
        FlexKeyCode.Tab -> if (hasModifier) FlexKeyAction.PassThrough else FlexKeyAction.PassAndHandle(FlexInput.Tab)
        FlexKeyCode.Enter -> if (tabFocus) FlexKeyAction.PassThrough else FlexKeyAction.Handle(FlexInput.Enter)
        FlexKeyCode.Space -> if (hasModifier || tabFocus) FlexKeyAction.PassThrough else FlexKeyAction.Handle(FlexInput.Text(" "))
        FlexKeyCode.Menu -> if (hasModifier) FlexKeyAction.PassThrough else FlexKeyAction.Handle(FlexInput.OpenSheet)
        FlexKeyCode.Escape -> FlexKeyAction.Handle(FlexInput.Escape)
        FlexKeyCode.Back -> FlexKeyAction.PassThrough
        FlexKeyCode.Backspace -> FlexKeyAction.Handle(FlexInput.Backspace)
        FlexKeyCode.Left -> FlexKeyAction.Handle(FlexInput.Arrow(Direction.Left))
        FlexKeyCode.Right -> FlexKeyAction.Handle(FlexInput.Arrow(Direction.Right))
        FlexKeyCode.Up -> FlexKeyAction.Handle(FlexInput.Arrow(Direction.Up))
        FlexKeyCode.Down -> FlexKeyAction.Handle(FlexInput.Arrow(Direction.Down))
        FlexKeyCode.Other -> when {
            hasModifier || text.isEmpty() -> FlexKeyAction.PassThrough
            tabFocus && text == " " -> FlexKeyAction.PassThrough
            isPrintable(text) -> FlexKeyAction.Handle(FlexInput.Text(text))
            else -> FlexKeyAction.PassThrough
        }
    }
}

/**
 * Pure state transition for AnyFlex.
 * [apps] is the list of candidate apps for the current interaction (all apps when searching or sheet is open).
 * [columns] is the rendered column count for arrow navigation.
 */
fun FlexState.on(input: FlexInput, apps: List<FlexApp>, columns: Int): FlexResult {
    return when (input) {
        is FlexInput.Text -> {
            if (input.ctrl || input.alt || input.meta || !isPrintable(input.text)) {
                return FlexResult(this)
            }
            val nextQuery = query + input.text
            val nextSelected = searchApps(apps, nextQuery).firstOrNull()?.component
            FlexResult(FlexState(query = nextQuery, sheetOpen = true, selected = nextSelected, tabFocus = false))
        }
        FlexInput.Backspace -> {
            if (query.isEmpty()) return FlexResult(this)
            val nextQuery = dropLastCodePoint(query)
            val visible = searchApps(apps, nextQuery)
            val nextSelected = if (nextQuery.isNotBlank()) {
                visible.firstOrNull()?.component
            } else {
                selected?.takeIf { sel -> visible.any { it.component == sel } }
            }
            FlexResult(copy(query = nextQuery, selected = nextSelected, tabFocus = false))
        }
        FlexInput.Tab -> {
            FlexResult(copy(tabFocus = true))
        }
        FlexInput.Escape, FlexInput.Back, FlexInput.DismissSheet -> {
            FlexResult(FlexState())
        }
        FlexInput.OpenSheet -> {
            FlexResult(copy(sheetOpen = true, tabFocus = false))
        }
        FlexInput.ToggleSheet -> {
            if (isSheetVisible(this)) {
                FlexResult(FlexState(tabFocus = tabFocus))
            } else {
                FlexResult(FlexState(query = "", sheetOpen = true, selected = null, tabFocus = tabFocus))
            }
        }
        FlexInput.Enter -> {
            val visible = if (query.isNotBlank()) searchApps(apps, query) else apps
            val target = effectiveSelection(this, visible) ?: return FlexResult(this)
            FlexResult(FlexState(), open = target)
        }
        is FlexInput.Arrow -> {
            val visible = if (query.isNotBlank()) searchApps(apps, query) else apps
            if (visible.isEmpty()) return FlexResult(copy(tabFocus = false))
            val cols = columns.coerceAtLeast(1)
            val currentIdx = visible.indexOfFirst { it.component == selected }
            if (currentIdx < 0) {
                return FlexResult(copy(selected = visible.first().component, tabFocus = false))
            }
            val nextIdx = moveIndex(currentIdx, visible.size, cols, input.direction)
            FlexResult(copy(selected = visible[nextIdx].component, tabFocus = false))
        }
    }
}

private fun moveIndex(index: Int, count: Int, cols: Int, direction: Direction): Int = when (direction) {
    Direction.Left -> if (index % cols > 0) index - 1 else index
    Direction.Right -> if (index % cols < cols - 1 && index + 1 < count) index + 1 else index
    Direction.Up -> if (index - cols >= 0) index - cols else index
    Direction.Down -> if (index + cols < count) index + cols else index
}
