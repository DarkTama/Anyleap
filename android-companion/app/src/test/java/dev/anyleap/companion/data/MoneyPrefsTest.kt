package dev.anyleap.companion.data

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class MoneyPrefsTest {
    @get:Rule val tmp = TemporaryFolder()
    private fun prefs() = MoneyPrefs(File(tmp.root, "money-ui.json"))

    @Test
    fun the_lock_is_off_and_nothing_is_dismissed_by_default() {
        assertFalse(prefs().lockOn.value)
        assertTrue(prefs().dismissedSetAside.value.isEmpty())
    }

    @Test
    fun the_lock_and_the_dismissed_names_survive_a_restart() {
        val p = prefs()
        assertTrue(p.setLock(true))
        assertTrue(p.dismissSetAside(listOf("money.bin.bad-100")))
        assertTrue(p.dismissSetAside(listOf("money.bin.bad-200")))
        val again = prefs()
        assertTrue(again.lockOn.value)
        assertEquals(setOf("money.bin.bad-100", "money.bin.bad-200"), again.dismissedSetAside.value)
        assertTrue(again.setLock(false))
        assertFalse(prefs().lockOn.value)
        assertEquals(2, prefs().dismissedSetAside.value.size)
    }

    @Test
    fun a_file_that_cannot_be_read_gives_the_defaults() {
        File(tmp.root, "money-ui.json").writeText("not json")
        assertFalse(prefs().lockOn.value)
    }

    @Test
    fun a_failed_write_changes_nothing() {
        // A directory where the file belongs: the write fails.
        File(tmp.root, "money-ui.json").mkdir()
        val p = prefs()
        assertFalse(p.setLock(true))
        assertFalse(p.lockOn.value)
    }

    @Test
    fun dismissing_never_touches_the_set_aside_files() {
        val aside = File(tmp.root, "money.bin.bad-100").also { it.writeText("kept") }
        prefs().dismissSetAside(listOf(aside.name))
        assertEquals("kept", aside.readText())
    }
}
