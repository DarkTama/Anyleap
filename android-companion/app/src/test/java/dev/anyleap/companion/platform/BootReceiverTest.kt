package dev.anyleap.companion.platform

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class BootReceiverTest {
    @Test
    fun boot_and_app_update_start_the_link() {
        assertTrue(startsLink("android.intent.action.BOOT_COMPLETED"))
        assertTrue(startsLink("android.intent.action.MY_PACKAGE_REPLACED"))
    }

    @Test
    fun anything_else_does_nothing() {
        assertFalse(startsLink(null))
        assertFalse(startsLink(""))
        assertFalse(startsLink("android.intent.action.PACKAGE_REPLACED"))
        assertFalse(startsLink("android.intent.action.LOCKED_BOOT_COMPLETED"))
        assertFalse(startsLink("dev.anyleap.companion.START"))
    }
}
