package dev.anyleap.companion.platform

import android.content.Context
import android.net.wifi.WifiManager
import android.os.Handler
import android.os.HandlerThread
import android.os.PowerManager
import android.os.SystemClock
import android.util.Log
import dev.anyleap.companion.data.SessionEffect
import dev.anyleap.companion.data.SessionEvent
import dev.anyleap.companion.data.Session
import dev.anyleap.companion.data.SessionState
import dev.anyleap.companion.data.pauses
import java.security.SecureRandom
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import uniffi.anyleap_proto.CameraWant

/**
 * The one camera session of the process: events go into [Session] from any thread, and
 * what it decides is done in order on one thread of its own, off the main one.
 */
class CameraControl(
    private val context: Context,
    private val port: () -> RequestPort,
    private val pcName: (pcId: String) -> String?,
) {
    private val session = Session<CameraWant>(SystemClock::elapsedRealtime)
    private val mutableState = MutableStateFlow<SessionState<CameraWant>>(SessionState.Idle)
    val state: StateFlow<SessionState<CameraWant>> = mutableState

    private val handler = Handler(HandlerThread("camera").apply { start() }.looper)
    private val notices by lazy { CameraNotices(context) }
    private val random = SecureRandom()

    // Both used on the camera thread only.
    private var encoder: CameraEncoder? = null
    private val wake by lazy {
        context.getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "anyleap:camera").apply { setReferenceCounted(false) }
    }
    private val wifi by lazy {
        @Suppress("DEPRECATION") // From Android 14 on the system makes this the low-latency mode.
        context.getSystemService(WifiManager::class.java)
            .createWifiLock(WifiManager.WIFI_MODE_FULL_LOW_LATENCY, "anyleap:camera").apply { setReferenceCounted(false) }
    }

    @Synchronized
    fun on(event: SessionEvent<CameraWant>) {
        val effects = session.on(event)
        mutableState.value = session.state
        // Posted inside the lock, so effects keep the order of the events.
        // A session that only pauses breaks its stream, so that the PC asks again.
        val broken = pauses(effects)
        if (effects.isNotEmpty()) handler.post { effects.forEach { run(it, broken) } }
    }

    /** A PC asks. The token tells this question's notification from an older one. */
    fun asked(pcId: String, request: ULong, want: CameraWant, retry: Boolean) =
        on(SessionEvent.Asked(pcId, request, want, random.nextInt(), notices.canAsk(), retry))

    fun name(pcId: String): String = pcName(pcId) ?: "a paired PC"

    private fun run(effect: SessionEffect<CameraWant>, broken: Boolean) {
        try {
            when (effect) {
                is SessionEffect.Answer -> {
                    Log.i(CAMERA_TAG, "answer ${effect.why.javaClass.simpleName}")
                    port().answerNot(effect.request, effect.why)
                }
                is SessionEffect.Stream -> encoder?.let { source ->
                    source.takeReadEnd()?.let {
                        Log.i(CAMERA_TAG, "stream begins")
                        port().answerFile(effect.request, it, null, source.mime)
                    }
                }
                is SessionEffect.Notify -> notices.ask(name(effect.pcId), effect.pcId, effect.token)
                SessionEffect.CancelAsk -> notices.cancelAsk()
                is SessionEffect.Open -> {
                    encoder?.close()
                    wake.acquire()
                    wifi.acquire()
                    encoder = CameraEncoder(context, effect.want, effect.gen, handler, ::on).also { it.open() }
                }
                SessionEffect.Close -> {
                    encoder?.close(broken)
                    encoder = null
                    if (wake.isHeld) wake.release()
                    if (wifi.isHeld) wifi.release()
                }
                is SessionEffect.Wait -> handler.postDelayed({ on(SessionEvent.WaitOver(effect.gen)) }, effect.ms)
            }
        } catch (e: Exception) {
            Log.w(CAMERA_TAG, "effect failed ${e.javaClass.simpleName}")
        }
    }
}
