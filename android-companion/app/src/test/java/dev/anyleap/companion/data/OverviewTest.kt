package dev.anyleap.companion.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import uniffi.anyleap_proto.BatteryWire
import uniffi.anyleap_proto.CellWire
import uniffi.anyleap_proto.FlexWire
import uniffi.anyleap_proto.ScreenWire
import uniffi.anyleap_proto.UsageWire
import uniffi.anyleap_proto.WifiWire

class OverviewTest {
    @Test
    fun maps_nulls_safely() {
        val ov = overviewWire(RawOverview())
        assertNull(ov.model)
        assertNull(ov.battery)
        assertNull(ov.storage)
        assertNull(ov.ram)
        assertNull(ov.wifi)
        assertNull(ov.cellular)
        assertNull(ov.screen)
        assertNull(ov.uptimeSecs)
        assertNull(ov.flex)
        assertEquals(FlexWire.WORKS, overviewWire(RawOverview(flex = FlexWire.WORKS)).flex)
    }

    @Test
    fun maps_readings_like_the_desktop_does() {
        val ov = overviewWire(
            RawOverview(
                model = "M", brand = "B", androidVersion = "16", securityPatch = "",
                batteryLevel = 100, batteryScale = 200, batteryStatus = 5, batteryTenthsC = 315, batteryHealth = 2,
                storageTotal = 100, storageFree = 40, ramTotal = 10, ramAvailable = 12,
                wifiRssi = -60, cellOperator = "Op", cellLevel = 7,
                interactive = true, locked = true, uptimeMs = 5_999,
            ),
        )
        assertEquals("M", ov.model)
        assertNull(ov.securityPatch)
        assertEquals(BatteryWire(50u, true, 31.5f, "Good"), ov.battery)
        assertEquals(UsageWire(60u, 100u), ov.storage)
        // More available than total must not wrap around.
        assertEquals(UsageWire(0u, 10u), ov.ram)
        assertEquals(WifiWire(null, 3u), ov.wifi)
        assertEquals(CellWire("Op", 4u), ov.cellular)
        assertEquals(ScreenWire.LOCKED, ov.screen)
        assertEquals(5uL, ov.uptimeSecs)
        assertEquals(ScreenWire.OFF, overviewWire(RawOverview(interactive = false, locked = true)).screen)
        assertEquals(false, overviewWire(RawOverview(batteryStatus = 3)).battery?.charging)
    }
}
