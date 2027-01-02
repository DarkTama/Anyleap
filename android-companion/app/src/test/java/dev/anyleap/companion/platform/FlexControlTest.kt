package dev.anyleap.companion.platform

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class FlexControlTest {
    @Test
    fun a_task_that_does_not_fit_an_int_is_refused() {
        assertEquals(0, flexTaskId(0u))
        assertEquals(Int.MAX_VALUE, flexTaskId(Int.MAX_VALUE.toUInt()))
        assertNull(flexTaskId(Int.MAX_VALUE.toUInt() + 1u))
        assertNull(flexTaskId(UInt.MAX_VALUE))
    }
}
