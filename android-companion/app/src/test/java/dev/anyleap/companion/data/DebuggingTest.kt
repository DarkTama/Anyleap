package dev.anyleap.companion.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class DebuggingTest {
    private val watch = ForeignWatch()
    private fun see(atMs: Long, notice: Boolean = true, online: Int = 1, claimed: Boolean = false) =
        watch.update(notice, online, claimed, atMs)

    @Test
    fun own_adb_within_grace_is_not_foreign() {
        assertEquals(DebugVerdict.Quiet, see(1_000))
        assertEquals(DebugVerdict.Quiet, see(1_000 + ADB_GRACE_MS - 1))
        // The PC claims it in time, and keeps claiming long after.
        assertEquals(DebugVerdict.Quiet, see(10_000, claimed = true))
        assertEquals(DebugVerdict.Quiet, see(100_000, claimed = true))
        // A claim that goes away starts a new grace period.
        assertEquals(DebugVerdict.Quiet, see(100_001))
    }

    @Test
    fun foreign_after_grace_without_claim() {
        see(1_000)
        assertEquals(DebugVerdict.Foreign, see(1_000 + ADB_GRACE_MS))
        assertEquals(1_000L, watch.unclaimedSinceMs)
    }

    @Test
    fun foreign_clears_when_notice_removed() {
        see(0)
        see(ADB_GRACE_MS)
        assertEquals(DebugVerdict.Quiet, see(ADB_GRACE_MS + 1, notice = false))
        assertEquals(DebugVerdict.Quiet, see(ADB_GRACE_MS + 2))
    }

    @Test
    fun with_no_pc_online_it_is_only_information() {
        assertEquals(DebugVerdict.Info, see(0, online = 0))
        assertEquals(DebugVerdict.Info, see(1_000_000, online = 0))
        // A PC that just came online gets the whole grace period to claim.
        assertEquals(DebugVerdict.Quiet, see(1_000_001))
    }

    @Test
    fun only_the_wireless_debugging_notice_counts() {
        assertTrue(isAdbNotice("android", "DEVELOPER_IMPORTANT", 62))
        assertFalse(isAdbNotice("android", "DEVELOPER_IMPORTANT", 63))
        assertFalse(isAdbNotice("android", "OTHER", 62))
        assertFalse(isAdbNotice("com.example", "DEVELOPER_IMPORTANT", 62))
    }

    @Test
    fun a_notice_left_behind_with_debugging_off_does_not_count() {
        assertTrue(noticeActive(posted = true, usbEnabled = false, wifiEnabled = true))
        assertFalse(noticeActive(posted = true, usbEnabled = false, wifiEnabled = false))
        assertFalse(noticeActive(posted = false, usbEnabled = true, wifiEnabled = true))
    }

    @Test
    fun the_dump_line_is_exactly_the_device_id() {
        assertEquals("anyleap-device-id=0123456789abcdef", dumpLine("0123456789abcdef" + "9".repeat(48)))
    }
}
