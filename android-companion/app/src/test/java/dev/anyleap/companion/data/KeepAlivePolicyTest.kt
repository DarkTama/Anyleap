package dev.anyleap.companion.data

import org.junit.Test
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue

class KeepAlivePolicyTest {
    @Test
    fun `below Android 12 the scan is not started because the legacy permissions are not declared`() {
        assertFalse(bleKeepAliveMayRun(29, scanGranted = true))
        assertFalse(bleKeepAliveMayRun(30, scanGranted = true))
    }

    @Test
    fun `from Android 12 it needs the scan permission`() {
        assertTrue(bleKeepAliveMayRun(31, scanGranted = true))
        assertFalse(bleKeepAliveMayRun(31, scanGranted = false))
        assertTrue(bleKeepAliveMayRun(36, scanGranted = true))
    }
}
