package dev.anyleap.companion.data

/**
 * Whether the low-power Bluetooth keep-alive scan may run. Before Android 12 a scan needs the
 * legacy Bluetooth permissions and a location permission, none of which the app declares, and even
 * reading the adapter's state throws without them: the scan is simply not started there.
 */
fun bleKeepAliveMayRun(sdk: Int, scanGranted: Boolean): Boolean = sdk >= 31 && scanGranted
