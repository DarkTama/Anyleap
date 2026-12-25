package dev.anyleap.companion.platform

import android.Manifest
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import dev.anyleap.companion.ui.onboarding.Access

/** The system side of the onboarding rows. Nothing is cached. */
object AccessGrants {
    /** The runtime permission behind a row, or null when the row is a settings page. */
    fun permission(access: Access): String? = when {
        access == Access.LocalNetwork && Build.VERSION.SDK_INT >= 37 -> Manifest.permission.ACCESS_LOCAL_NETWORK
        access == Access.Notifications && Build.VERSION.SDK_INT >= 33 -> Manifest.permission.POST_NOTIFICATIONS
        access == Access.NearbyDevices && Build.VERSION.SDK_INT >= 31 -> Manifest.permission.BLUETOOTH_SCAN
        else -> null
    }

    fun current(context: Context): Set<Access> = Access.entries.filter { granted(context, it) }.toSet()

    private fun granted(context: Context, access: Access): Boolean = when (access) {
        Access.NotificationAccess ->
            context.packageName in NotificationManagerCompat.getEnabledListenerPackages(context)
        Access.Background ->
            context.getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(context.packageName)
        else -> permission(access)?.let {
            ContextCompat.checkSelfPermission(context, it) == PackageManager.PERMISSION_GRANTED
        } ?: false
    }

    fun openSettings(context: Context, access: Access) {
        val action = when (access) {
            Access.NotificationAccess -> Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS
            // Open App info directly: the global battery list hides the app under its default filter.
            Access.Background -> return openAppInfo(context)
            else -> return openAppInfo(context)
        }
        try {
            context.startActivity(Intent(action))
        } catch (e: ActivityNotFoundException) {
            openAppInfo(context)
        }
    }

    /** AnyLeap changes nothing itself: the user turns debugging off or on there. */
    fun openDeveloperOptions(context: Context) {
        try {
            context.startActivity(Intent(Settings.ACTION_APPLICATION_DEVELOPMENT_SETTINGS))
        } catch (e: ActivityNotFoundException) {
            context.startActivity(Intent(Settings.ACTION_SETTINGS))
        }
    }

    /** Do Not Disturb settings, or the nearest page this ROM has. */
    fun openDndSettings(context: Context) {
        for (action in listOf(ZEN_MODE_SETTINGS, Settings.ACTION_SOUND_SETTINGS, Settings.ACTION_SETTINGS)) {
            try {
                context.startActivity(Intent(action))
                return
            } catch (e: ActivityNotFoundException) {
                // Next one.
            }
        }
    }

    // Not in the SDK as a constant.
    private const val ZEN_MODE_SETTINGS = "android.settings.ZEN_MODE_SETTINGS"

    fun openAppInfo(context: Context) = context.startActivity(
        Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null)),
    )
}
