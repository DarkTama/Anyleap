package dev.anyleap.companion.data

import uniffi.anyleap_proto.BatteryWire
import uniffi.anyleap_proto.CellWire
import uniffi.anyleap_proto.FlexWire
import uniffi.anyleap_proto.PhoneOverviewWire
import uniffi.anyleap_proto.ScreenWire
import uniffi.anyleap_proto.UsageWire
import uniffi.anyleap_proto.WifiWire

/** What the phone reads, before it is shaped for the wire. Null means the reading failed. */
data class RawOverview(
    val model: String? = null,
    val brand: String? = null,
    val androidVersion: String? = null,
    val securityPatch: String? = null,
    val batteryLevel: Int? = null,
    val batteryScale: Int? = null,
    val batteryStatus: Int? = null,
    val batteryTenthsC: Int? = null,
    val batteryHealth: Int? = null,
    val storageTotal: Long? = null,
    val storageFree: Long? = null,
    val ramTotal: Long? = null,
    val ramAvailable: Long? = null,
    val wifiRssi: Int? = null,
    val cellOperator: String? = null,
    val cellLevel: Int? = null,
    val interactive: Boolean? = null,
    val locked: Boolean? = null,
    val uptimeMs: Long? = null,
    val flex: FlexWire? = null,
)

/** Same value names and signal scale as the desktop's own reading, so it maps them 1:1. */
fun overviewWire(raw: RawOverview): PhoneOverviewWire = PhoneOverviewWire(
    model = raw.model.orNull(),
    brand = raw.brand.orNull(),
    androidVersion = raw.androidVersion.orNull(),
    securityPatch = raw.securityPatch.orNull(),
    battery = battery(raw),
    storage = usage(raw.storageTotal, raw.storageFree),
    ram = usage(raw.ramTotal, raw.ramAvailable),
    wifi = raw.wifiRssi?.let { WifiWire(null, wifiLevel(it)) },
    cellular = if (raw.cellOperator.orNull() == null && raw.cellLevel == null) null
    else CellWire(raw.cellOperator.orNull(), raw.cellLevel?.coerceIn(0, 4)?.toUByte()),
    screen = raw.interactive?.let {
        if (!it) ScreenWire.OFF else if (raw.locked == true) ScreenWire.LOCKED else ScreenWire.ON
    },
    uptimeSecs = raw.uptimeMs?.let { (it / 1000).toULong() },
    flex = raw.flex,
)

private fun String?.orNull() = this?.takeIf { it.isNotBlank() }

private fun usage(total: Long?, free: Long?): UsageWire? {
    if (total == null || free == null || total <= 0) return null
    return UsageWire((total - free).coerceIn(0, total).toULong(), total.toULong())
}

private fun wifiLevel(rssi: Int): UByte = when {
    rssi >= -55 -> 4
    rssi >= -66 -> 3
    rssi >= -77 -> 2
    rssi >= -88 -> 1
    else -> 0
}.toUByte()

private fun battery(raw: RawOverview): BatteryWire? {
    val level = raw.batteryLevel?.let { level ->
        val scale = raw.batteryScale ?: 100
        if (level < 0 || scale <= 0) null else (level * 100 / scale).toUInt()
    }
    // The system's status codes: 2 charging, 5 full.
    val charging = raw.batteryStatus?.let { it == 2 || it == 5 }
    val temp = raw.batteryTenthsC?.let { it / 10f }
    val health = when (raw.batteryHealth) {
        2 -> "Good"
        3 -> "Overheat"
        4 -> "Dead"
        5 -> "Over voltage"
        6 -> "Unspecified failure"
        7 -> "Cold"
        else -> null
    }
    if (level == null && charging == null && temp == null && health == null) return null
    return BatteryWire(level, charging, temp, health)
}
