package dev.anyleap.companion.platform

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.util.Log

/** The broadcasts after which the phone link has to come back by itself: a reboot, an app update. */
fun startsLink(action: String?): Boolean =
    action == Intent.ACTION_BOOT_COMPLETED || action == Intent.ACTION_MY_PACKAGE_REPLACED

class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (!startsLink(intent.action)) return
        // A refused start (the system forbids it right now) must not take the app down with it.
        runCatching { LinkService.start(context) }
            .onFailure { Log.w("AnyLeapLink", "start after ${intent.action} refused: ${it.javaClass.simpleName}") }
    }
}
