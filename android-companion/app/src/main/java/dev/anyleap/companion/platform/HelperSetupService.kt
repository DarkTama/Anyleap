package dev.anyleap.companion.platform

import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.app.RemoteInput
import dev.anyleap.companion.BuildConfig
import dev.anyleap.companion.CompanionApp
import dev.anyleap.companion.data.HelperState
import dev.anyleap.companion.data.Step
import kotlin.concurrent.thread

/**
 * Takes the pairing code from the notification and holds the process while the set-up runs: the
 * user is in Android's settings then, and a background process may be frozen or ended. A
 * `shortService`, in the manifest only of a build with the helper, and not exported.
 */
class HelperSetupService : Service() {
    /** Replies still being worked on; touched on the main thread only. */
    private var running = 0

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val app = application as CompanionApp
        val state = app.helper.setup.state.value
        // Owed for every start, also one that brings nothing to do.
        val notice = PairingNotice(this)
            .build(state as? HelperState.Working ?: HelperState.Working(Step.Pairing))
        if (Build.VERSION.SDK_INT >= 34) {
            startForeground(HELPER_NOTICE_ID, notice, ServiceInfo.FOREGROUND_SERVICE_TYPE_SHORT_SERVICE)
        } else {
            startForeground(HELPER_NOTICE_ID, notice)
        }
        val code = intent?.let { RemoteInput.getResultsFromIntent(it) }?.getCharSequence(EXTRA_HELPER_CODE)?.toString()
        running++
        thread {
            try {
                if (BuildConfig.HELPER && code != null) app.helper.setup.code(code)
            } finally {
                mainExecutor.execute {
                    // A second reply is dropped at once and must not take the first one's hold.
                    if (--running == 0) end()
                }
            }
        }
        return START_NOT_STICKY
    }

    /** Android's limit for a short service; it must be gone within seconds. */
    override fun onTimeout(startId: Int) = end()

    /** The notice stays, and says how it went. */
    private fun end() {
        stopForeground(STOP_FOREGROUND_DETACH)
        (application as CompanionApp).helper.refreshNotice()
        stopSelf()
    }
}
