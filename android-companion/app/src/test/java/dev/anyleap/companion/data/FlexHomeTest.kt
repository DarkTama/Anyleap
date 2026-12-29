package dev.anyleap.companion.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class FlexHomeTest {
    private val apps = listOf(
        FlexApp("a.books/.Main", "Books"),
        FlexApp("a.browser/.Main", "Browser"),
        FlexApp("a.calc/.Main", "Calculator"),
        FlexApp("a.cal/.Main", "Calendar"),
        FlexApp("a.cam/.Main", "Camera"),
        FlexApp("a.maps/.Main", "Google Maps"),
        FlexApp("a.road/.Main", "Roadmaps"),
        FlexApp("a.cafe/.Main", "Café"),
    )

    @Test
    fun printable_character_appends_to_query_and_opens_sheet_from_anywhere() {
        val start = FlexState(query = "", sheetOpen = false, selected = "a.books/.Main")
        val res = start.on(FlexInput.Text("c"), apps, columns = 3)
        assertEquals("c", res.state.query)
        assertTrue(res.state.sheetOpen)
        assertNull(res.open)
        // First matching result becomes selected.
        assertEquals("a.cafe/.Main", res.state.selected)
    }

    @Test
    fun printable_character_after_arrow_navigation_still_reaches_search() {
        val afterArrows = FlexState(query = "ca", sheetOpen = true, selected = "a.cam/.Main")
        val res = afterArrows.on(FlexInput.Text("l"), apps, columns = 3)
        assertEquals("cal", res.state.query)
        assertTrue(res.state.sheetOpen)
        assertEquals("a.calc/.Main", res.state.selected)
    }

    @Test
    fun characters_with_ctrl_alt_or_meta_are_ignored() {
        val start = FlexState(query = "a", sheetOpen = true, selected = "a.books/.Main")
        assertEquals(start, start.on(FlexInput.Text("c", ctrl = true), apps, 3).state)
        assertEquals(start, start.on(FlexInput.Text("f", alt = true), apps, 3).state)
        assertEquals(start, start.on(FlexInput.Text("k", meta = true), apps, 3).state)
    }

    @Test
    fun control_characters_are_ignored() {
        val start = FlexState(query = "ab", sheetOpen = true)
        assertEquals(start, start.on(FlexInput.Text("\n"), apps, 3).state)
        assertEquals(start, start.on(FlexInput.Text("\t"), apps, 3).state)
        assertEquals(start, start.on(FlexInput.Text("\u007f"), apps, 3).state)
    }

    @Test
    fun backspace_removes_one_whole_code_point() {
        val emoji = "\uD83D\uDE00" // grinning face surrogate pair
        val start = FlexState(query = "a$emoji", sheetOpen = true)
        val afterEmoji = start.on(FlexInput.Backspace, apps, 3).state
        assertEquals("a", afterEmoji.query)
        assertTrue(afterEmoji.sheetOpen)

        val afterA = afterEmoji.on(FlexInput.Backspace, apps, 3).state
        assertEquals("", afterA.query)
        assertTrue(afterA.sheetOpen)

        // Empty query stays empty and keeps sheet state.
        assertEquals("", afterA.on(FlexInput.Backspace, apps, 3).state.query)
    }

    @Test
    fun escape_back_and_dismiss_clear_query_and_sheet() {
        val busy = FlexState(query = "cam", sheetOpen = true, selected = "a.cam/.Main")
        for (input in listOf(FlexInput.Escape, FlexInput.Back, FlexInput.DismissSheet)) {
            val res = busy.on(input, apps, 3)
            assertEquals("", res.state.query)
            assertFalse(res.state.sheetOpen)
            assertNull(res.state.selected)
            assertNull(res.open)
        }
    }

    @Test
    fun toggle_sheet_opens_when_closed_and_clears_when_open() {
        val opened = FlexState().on(FlexInput.ToggleSheet, apps, 3).state
        assertTrue(opened.sheetOpen)
        assertEquals("", opened.query)

        val closed = FlexState(query = "cam", sheetOpen = true, selected = "a.cam/.Main")
            .on(FlexInput.ToggleSheet, apps, 3).state
        assertFalse(closed.sheetOpen)
        assertEquals("", closed.query)
        assertNull(closed.selected)
    }

    @Test
    fun enter_opens_selected_app_or_first_result_while_searching() {
        // Selected app with no query.
        val fromSelection = FlexState(selected = "a.cam/.Main").on(FlexInput.Enter, apps, 3)
        assertEquals("a.cam/.Main", fromSelection.open)
        assertEquals("", fromSelection.state.query)
        assertFalse(fromSelection.state.sheetOpen)

        // Searching with no selection opens first result.
        val fromSearch = FlexState(query = "cam", sheetOpen = true, selected = null)
            .on(FlexInput.Enter, apps, 3)
        assertEquals("a.cam/.Main", fromSearch.open)

        // Searching with stale selection falls back to first result.
        val fromStale = FlexState(query = "cam", sheetOpen = true, selected = "gone.app/.Main")
            .on(FlexInput.Enter, apps, 3)
        assertEquals("a.cam/.Main", fromStale.open)

        // Searching with valid selection opens that selection.
        val fromPicked = FlexState(query = "ca", sheetOpen = true, selected = "a.cam/.Main")
            .on(FlexInput.Enter, apps, 3)
        assertEquals("a.cam/.Main", fromPicked.open)

        // No selection and no query opens nothing.
        assertNull(FlexState().on(FlexInput.Enter, apps, 3).open)

        // No search result opens nothing even with a stale selection.
        assertNull(FlexState(query = "zzz", sheetOpen = true, selected = "a.cam/.Main").on(FlexInput.Enter, apps, 3).open)
    }

    @Test
    fun arrows_move_by_row_and_column_and_stop_at_edges() {
        // 5 items in 3 columns:
        // [0:Books, 1:Browser, 2:Calculator]
        // [3:Calendar, 4:Camera]
        val grid = apps.take(5)
        // Starting with no selection picks the first item.
        assertEquals("a.books/.Main", FlexState().on(FlexInput.Arrow(Direction.Right), grid, 3).state.selected)

        val at0 = FlexState(selected = grid[0].component)
        assertEquals(grid[0].component, at0.on(FlexInput.Arrow(Direction.Left), grid, 3).state.selected)
        assertEquals(grid[0].component, at0.on(FlexInput.Arrow(Direction.Up), grid, 3).state.selected)
        assertEquals(grid[1].component, at0.on(FlexInput.Arrow(Direction.Right), grid, 3).state.selected)
        assertEquals(grid[3].component, at0.on(FlexInput.Arrow(Direction.Down), grid, 3).state.selected)

        // Right edge of row 0 does not wrap to row 1.
        val at2 = FlexState(selected = grid[2].component)
        assertEquals(grid[2].component, at2.on(FlexInput.Arrow(Direction.Right), grid, 3).state.selected)
        // Below row 0 col 2 there is no item, so Down stops.
        assertEquals(grid[2].component, at2.on(FlexInput.Arrow(Direction.Down), grid, 3).state.selected)

        // Left edge of row 1 does not wrap to row 0.
        val at3 = FlexState(selected = grid[3].component)
        assertEquals(grid[3].component, at3.on(FlexInput.Arrow(Direction.Left), grid, 3).state.selected)
        assertEquals(grid[0].component, at3.on(FlexInput.Arrow(Direction.Up), grid, 3).state.selected)
        assertEquals(grid[4].component, at3.on(FlexInput.Arrow(Direction.Right), grid, 3).state.selected)

        // Last item stops on Right and Down.
        val at4 = FlexState(selected = grid[4].component)
        assertEquals(grid[4].component, at4.on(FlexInput.Arrow(Direction.Right), grid, 3).state.selected)
        assertEquals(grid[4].component, at4.on(FlexInput.Arrow(Direction.Down), grid, 3).state.selected)
    }

    @Test
    fun selection_survives_changed_list_and_column_count() {
        val state = FlexState(sheetOpen = true, selected = "a.cam/.Main")
        // Same app list resized from 3 columns to 2 columns:
        // [0:Books, 1:Browser], [2:Calculator, 3:Calendar], [4:Camera, 5:Google Maps]
        val movedDown = state.on(FlexInput.Arrow(Direction.Down), apps, 2).state
        assertEquals("a.road/.Main", movedDown.selected)

        // An app inserted before the selected one does not shift selection off Camera.
        val withNew = listOf(FlexApp("a.alarm/.Main", "Alarm")) + apps
        assertEquals("a.cam/.Main", effectiveSelection(state, withNew))
        // Moving right from Camera still moves relative to Camera's new position.
        assertEquals("a.maps/.Main", state.on(FlexInput.Arrow(Direction.Right), withNew, 4).state.selected)
    }

    @Test
    fun search_ignores_case_and_accents_and_ranks_word_starts_before_middle() {
        assertEquals(listOf("a.cafe/.Main"), searchApps(apps, "CAFE").map { it.component })
        assertEquals(listOf("a.cafe/.Main"), searchApps(apps, "café").map { it.component })

        val mapResults = searchApps(apps, "map").map { it.label }
        // "Google Maps" starts a word with "map"; "Roadmaps" has it in the middle.
        assertEquals(listOf("Google Maps", "Roadmaps"), mapResults)

        val directFirst = listOf(
            FlexApp("a.road/.Main", "Roadmaps"),
            FlexApp("a.gmaps/.Main", "Google Maps"),
            FlexApp("a.maps/.Main", "Maps"),
        )
        assertEquals(listOf("Maps", "Google Maps", "Roadmaps"), searchApps(directFirst, "map").map { it.label })
    }

    @Test
    fun favourite_apps_preserve_order_and_hide_missing_apps() {
        val favs = listOf("a.cam/.Main", "gone.app/.Main", "a.books/.Main")
        assertEquals(
            listOf("a.cam/.Main", "a.books/.Main"),
            favouriteApps(apps, favs).map { it.component },
        )
    }

    @Test
    fun tab_passes_focus_through_and_routes_enter_and_space_to_focused_element() {
        // Tab (and Shift+Tab) pass through to focus traversal and enter tab-focus mode.
        val tabAction = routeKey(FlexKeyCode.Tab, text = "", tabFocus = false)
        assertEquals(FlexKeyAction.PassAndHandle(FlexInput.Tab), tabAction)
        val tabbed = FlexState(selected = "a.cam/.Main").on(FlexInput.Tab, apps, 3).state
        assertTrue(tabbed.tabFocus)

        // Modifier combos with Tab (e.g. Ctrl+Tab, Alt+Tab) just pass through without entering tab-focus mode.
        assertEquals(FlexKeyAction.PassThrough, routeKey(FlexKeyCode.Tab, text = "", tabFocus = false, ctrl = true))
        assertEquals(FlexKeyAction.PassThrough, routeKey(FlexKeyCode.Tab, text = "", tabFocus = false, alt = true))

        // While tab-focus is active, Enter and Space pass through to the focused control.
        assertEquals(FlexKeyAction.PassThrough, routeKey(FlexKeyCode.Enter, text = "", tabFocus = true))
        assertEquals(FlexKeyAction.PassThrough, routeKey(FlexKeyCode.Space, text = " ", tabFocus = true))
        assertEquals(FlexKeyAction.PassThrough, routeKey(FlexKeyCode.Other, text = " ", tabFocus = true))

        // Without tab-focus, Enter opens selection and Space appends to search.
        assertEquals(FlexKeyAction.Handle(FlexInput.Enter), routeKey(FlexKeyCode.Enter, text = "", tabFocus = false))
        assertEquals(FlexKeyAction.Handle(FlexInput.Text(" ")), routeKey(FlexKeyCode.Space, text = " ", tabFocus = false))
    }

    @Test
    fun typing_or_arrows_after_tab_return_enter_and_space_to_search_and_selection() {
        val tabbed = FlexState(query = "ca", sheetOpen = true, selected = "a.cam/.Main", tabFocus = true)

        // Typing a non-space printable char exits tab-focus mode.
        val typeAction = routeKey(FlexKeyCode.Other, text = "l", tabFocus = true)
        assertEquals(FlexKeyAction.Handle(FlexInput.Text("l")), typeAction)
        val afterType = tabbed.on(FlexInput.Text("l"), apps, 3).state
        assertFalse(afterType.tabFocus)
        assertEquals("cal", afterType.query)
        assertEquals(FlexKeyAction.Handle(FlexInput.Enter), routeKey(FlexKeyCode.Enter, text = "", tabFocus = afterType.tabFocus))
        assertEquals(FlexKeyAction.Handle(FlexInput.Text(" ")), routeKey(FlexKeyCode.Space, text = " ", tabFocus = afterType.tabFocus))

        // Arrow keys also exit tab-focus mode.
        val arrowAction = routeKey(FlexKeyCode.Down, text = "", tabFocus = true)
        assertEquals(FlexKeyAction.Handle(FlexInput.Arrow(Direction.Down)), arrowAction)
        val afterArrow = tabbed.on(FlexInput.Arrow(Direction.Down), apps, 3).state
        assertFalse(afterArrow.tabFocus)
        assertEquals(FlexKeyAction.Handle(FlexInput.Enter), routeKey(FlexKeyCode.Enter, text = "", tabFocus = afterArrow.tabFocus))

        // Escape clears tab-focus mode too.
        assertFalse(tabbed.on(FlexInput.Escape, apps, 3).state.tabFocus)

        // Toggling the sheet open preserves tab-focus so pressing Enter again can close it.
        val openedByButton = FlexState(tabFocus = true).on(FlexInput.ToggleSheet, apps, 3).state
        assertTrue(openedByButton.sheetOpen)
        assertTrue(openedByButton.tabFocus)
    }

    @Test
    fun menu_key_always_opens_the_all_apps_sheet() {
        assertEquals(
            FlexKeyAction.Handle(FlexInput.OpenSheet),
            routeKey(FlexKeyCode.Menu, text = "", tabFocus = false),
        )
        assertEquals(
            FlexKeyAction.Handle(FlexInput.OpenSheet),
            routeKey(FlexKeyCode.Menu, text = "", tabFocus = true),
        )
        assertEquals(
            FlexKeyAction.PassThrough,
            routeKey(FlexKeyCode.Menu, text = "", tabFocus = false, ctrl = true),
        )

        val opened = FlexState(tabFocus = true).on(FlexInput.OpenSheet, apps, 3).state
        assertTrue(opened.sheetOpen)
        assertFalse(opened.tabFocus)

        // Pressing Menu again leaves the sheet open instead of closing it.
        val stillOpen = opened.on(FlexInput.OpenSheet, apps, 3).state
        assertTrue(stillOpen.sheetOpen)
        assertEquals("", stillOpen.query)

        val withQuery = FlexState(query = "ca", sheetOpen = true, selected = "a.cam/.Main")
            .on(FlexInput.OpenSheet, apps, 3).state
        assertTrue(withQuery.sheetOpen)
        assertEquals("ca", withQuery.query)
        assertEquals("a.cam/.Main", withQuery.selected)
    }
}
