package dev.anyleap.companion.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class FlexLaunchTest {
    @Test
    fun only_the_portrait_orientations_count() {
        listOf(1, 7, 9, 12).forEach { assertTrue("$it", isPortraitOnly(it)) }
        listOf(-2, -1, 0, 2, 3, 4, 6, 8, 10, 11, 13, 14).forEach { assertFalse("$it", isPortraitOnly(it)) }
    }

    @Test
    fun portrait_app_is_started_filling_and_others_as_today() {
        val starts = mutableListOf<Int?>()
        startFilling(portraitOnly = true) { starts += it }
        startFilling(portraitOnly = false) { starts += it }
        assertEquals(listOf(6, null), starts)
    }

    @Test
    fun a_refused_filling_start_falls_back_once() {
        val starts = mutableListOf<Int?>()
        startFilling(portraitOnly = true) { mode ->
            starts += mode
            if (mode != null) throw SecurityException("refused")
        }
        assertEquals(listOf(6, null), starts)
    }
}
