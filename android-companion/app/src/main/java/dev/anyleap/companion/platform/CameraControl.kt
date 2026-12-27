package dev.anyleap.companion.platform

import android.content.Context
import android.net.wifi.WifiManager
import android.os.Handler
import android.os.HandlerThread
import android.os.PowerManager
import android.os.SystemClock
import android.util.Log
import dev.anyleap.companion.data.CAMERA_WAIT_MS
import dev.anyleap.companion.data.CameraEffect
import dev.anyleap.companion.data.CameraEvent
import dev.anyleap.companion.data.CameraSession
import dev.anyleap.companion.data.CameraState
import java.security.SecureRandom
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import uniffi.anyleap_proto.CameraWant

/**
 * The one camera session of the process: events go into [CameraSession] from any thread, and
 * what it decides is done in order on one thread of its own, off the main one.
 */
class CameraControl(
    private val context: Context,
    private val port: () -> RequestPort,
    private val pcName: (pcId: String) -> String?,
) {
    private val session = CameraSession(SystemClock::elapsedRealtime)
    private val mutableState = MutableStateFlow<CameraState>(CameraState.Idle)
    val state: StateFlow<CameraState> = mutableState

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
            .createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "anyleap:camera").apply { setReferenceCounted(false) }
    }

    @Synchronized
    fun on(event: CameraEvent) {
        val effects = session.on(event)
        mutableState.value = session.state
        // Posted inside the lock, so effects keep the order of the events.
        if (effects.isNotEmpty()) handler.post { effects.forEach { run(it) } }
    }

    /** A PC asks. The token tells this question's notification from an older one. */
    fun asked(pcId: String, request: ULong, want: CameraWant) =
        on(CameraEvent.Asked(pcId, request, want, random.nextInt(), notices.canAsk()))

    fun name(pcId: String): String = pcName(pcId) ?: "a paired PC"

    private fun run(effect: CameraEffect) {
        try {
            when (effect) {
                is CameraEffect.Answer -> {
                    Log.i(CAMERA_TAG, "answer ${effect.why.javaClass.simpleName}")
                    port().answerNot(effect.request, effect.why)
                }
                is CameraEffect.Stream -> encoder?.takeReadEnd()?.let {
                    Log.i(CAMERA_TAG, "stream begins")
                    port().answerFile(effect.request, it, null, "video/h264")
                }
                is CameraEffect.Notify -> notices.ask(name(effect.pcId), effect.pcId, effect.token)
                CameraEffect.CancelAsk -> notices.cancelAsk()
                is CameraEffect.Open -> {
                    encoder?.close()
                    wake.acquire()
                    wifi.acquire()
                    encoder = CameraEncoder(context, effect.want, effect.gen, handler, ::on).also { it.open() }
                }
                CameraEffect.Close -> {
                    encoder?.close()
                    encoder = null
                    if (wake.isHeld) wake.release()
                    if (wifi.isHeld) wifi.release()
                }
                is CameraEffect.Wait -> handler.postDelayed({ on(CameraEvent.WaitOver(effect.gen)) }, CAMERA_WAIT_MS)
            }
        } catch (e: Exception) {
            Log.w(CAMERA_TAG, "effect failed ${e.javaClass.simpleName}")
        }
    }
}
