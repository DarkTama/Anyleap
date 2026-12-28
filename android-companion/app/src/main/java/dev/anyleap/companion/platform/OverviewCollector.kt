package dev.anyleap.companion.platform

import android.app.ActivityManager
import android.app.KeyguardManager
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.net.wifi.WifiManager
import android.os.BatteryManager
import android.os.Build
import android.os.Environment
import android.os.PowerManager
import android.os.StatFs
import android.os.SystemClock
import android.telephony.TelephonyManager
import androidx.core.content.ContextCompat
import dev.anyleap.companion.CompanionApp
import dev.anyleap.companion.data.RawOverview
import dev.anyleap.companion.data.flexSupport
import uniffi.anyleap_proto.FlexWire

/** Reads the Overview. Needs no permission beyond the ones already declared; asks for none. */
class OverviewCollector(private val context: Context) {
    fun read(): RawOverview {
        // Sticky: registering without a receiver returns the last battery state.
        val battery = ContextCompat.registerReceiver(
            context, null, IntentFilter(Intent.ACTION_BATTERY_CHANGED), ContextCompat.RECEIVER_NOT_EXPORTED,
        )
        fun extra(name: String) = battery?.getIntExtra(name, Int.MIN_VALUE)?.takeIf { it != Int.MIN_VALUE }
        val storage = attempt { StatFs(Environment.getDataDirectory().path) }
        val memory = attempt {
            ActivityManager.MemoryInfo().also { service(ActivityManager::class.java).getMemoryInfo(it) }
        }
        // -127 is the system's "not connected". The network name is not read: it needs location.
        @Suppress("DEPRECATION")
        val rssi = attempt { service(WifiManager::class.java).connectionInfo.rssi }?.takeIf { it > -127 }
        val phone = attempt { service(TelephonyManager::class.java) }
        return RawOverview(
            model = Build.MODEL,
            brand = Build.BRAND,
            androidVersion = Build.VERSION.RELEASE,
            securityPatch = Build.VERSION.SECURITY_PATCH,
            batteryLevel = extra(BatteryManager.EXTRA_LEVEL),
            batteryScale = extra(BatteryManager.EXTRA_SCALE),
            batteryStatus = extra(BatteryManager.EXTRA_STATUS),
            batteryTenthsC = extra(BatteryManager.EXTRA_TEMPERATURE),
            batteryHealth = extra(BatteryManager.EXTRA_HEALTH),
            storageTotal = storage?.totalBytes,
            storageFree = storage?.availableBytes,
            ramTotal = memory?.totalMem,
            ramAvailable = memory?.availMem,
            wifiRssi = rssi,
            cellOperator = attempt { phone?.networkOperatorName },
            cellLevel = attempt { phone?.signalStrength?.level },
            interactive = service(PowerManager::class.java).isInteractive,
            locked = service(KeyguardManager::class.java).isKeyguardLocked,
            uptimeMs = SystemClock.elapsedRealtime(),
            flex = flex(),
        )
    }

    fun flex(): FlexWire = flexSupport(
        context.packageManager.hasSystemFeature(PackageManager.FEATURE_ACTIVITIES_ON_SECONDARY_DISPLAYS),
        (context.applicationContext as CompanionApp).flexNote.worked.value,
        Build.FINGERPRINT,
    )

    private fun <T> service(type: Class<T>): T = context.getSystemService(type)!!

    /** A reading a phone refuses or lacks is left out, not fatal. */
    private fun <T> attempt(read: () -> T): T? = runCatching(read).getOrNull()
}
