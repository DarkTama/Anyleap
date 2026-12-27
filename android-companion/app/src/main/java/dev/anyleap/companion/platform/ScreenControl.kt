package dev.anyleap.companion.platform

import android.content.Context
import android.media.projection.MediaProjection
import android.os.Handler
import android.os.HandlerThread
import android.os.PowerManager
import android.os.SystemClock
import android.util.Log
import dev.anyleap.companion.data.SESSION_WAIT_MS
import dev.anyleap.companion.data.Session
import dev.anyleap.companion.data.SessionEffect
import dev.anyleap.companion.data.SessionEvent
import dev.anyleap.companion.data.SessionState
import dev.anyleap.companion.data.pauses
import java.security.SecureRandom
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import uniffi.anyleap_proto.ScreenWant

/**
 * The one screen session of the process. It follows the camera's rules; what differs is here: the
 * consent's projection is kept while the session waits and released when it ends.
 */
class ScreenControl(
    private val context: Context,
    private val port: () -> RequestPort,
    private val pcName: (pcId: String) -> String?,
) {
    private val session = Session<ScreenWant>(SystemClock::elapsedRealtime)
    private val mutableState = MutableStateFlow<SessionState<ScreenWant>>(SessionState.Idle)
    val state: StateFlow<SessionState<ScreenWant>> = mutableState

    private val handler = Handler(HandlerThread("screen").apply { start() }.looper)
    private val notices by lazy { ScreenNotices(context) }
    private val random = SecureRandom()

    /** The consent in use, on the screen thread only. */
    private var share: ScreenEncoder? = null

    /** Held while waiting too: the wait's timer stands still while the phone sleeps. */
    private val wake by lazy {
        context.getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "anyleap:screen").apply { setReferenceCounted(false) }
    }

    @Synchronized
    fun on(event: SessionEvent<ScreenWant>) {
        val effects = session.on(event)
        mutableState.value = session.state
        val pause = pauses(effects)
        // Posted inside the lock, so effects keep the order of the events.
        if (effects.isNotEmpty()) handler.post { effects.forEach { run(it, pause) } }
    }

    /** A PC asks. The token tells this question's notification from an older one. */
    fun asked(pcId: String, request: ULong, want: ScreenWant, retry: Boolean) =
        on(SessionEvent.Asked(pcId, request, want, random.nextInt(), notices.canAsk(), retry))

    fun name(pcId: String): String = pcName(pcId) ?: "a paired PC"

    fun asking(pcId: String, token: Int) =
        state.value.let { it is SessionState.Asking && it.pcId == pcId && it.token == token }

    /**
     * The user agreed to Android's question. [take] turns the consent into a projection and runs
     * only while that question is still asked: afterwards nothing can be shared with it.
     */
    @Synchronized
    fun granted(pcId: String, token: Int, take: () -> MediaProjection?) {
        if (!asking(pcId, token)) return
        val projection = try {
            take()
        } catch (e: Exception) {
            Log.i(SCREEN_TAG, "consent refused ${e.javaClass.simpleName}")
            null
        }
        if (projection == null) return on(SessionEvent.Ended(pcId))
        // Before the tap is told, so that the display is there when the stream is asked for.
        handler.post { begin(projection) }
        on(SessionEvent.Tapped(pcId, token))
    }

    private fun begin(projection: MediaProjection) {
        share?.release()
        share = try {
            ScreenEncoder(context, projection, handler, ::on, ::stopped)
        } catch (e: Exception) {
            Log.i(SCREEN_TAG, "no display ${e.javaClass.simpleName}")
            runCatching { projection.stop() }
            null
        }
    }

    /** Android ended the projection, in whatever state: the stream ends cleanly, and the session. */
    private fun stopped(which: ScreenEncoder) {
        if (which !== share) return
        which.release()
        share = null
        // A question for a new session is left alone.
        on(SessionEvent.SystemStopped)
    }

    private fun run(effect: SessionEffect<ScreenWant>, pause: Boolean) {
        try {
            when (effect) {
                is SessionEffect.Answer -> {
                    Log.i(SCREEN_TAG, "answer ${effect.why.javaClass.simpleName}")
                    port().answerNot(effect.request, effect.why)
                }
                is SessionEffect.Stream -> share?.takeReadEnd()?.let {
                    Log.i(SCREEN_TAG, "stream begins")
                    port().answerFile(effect.request, it, null, "video/h264")
                }
                is SessionEffect.Notify -> notices.ask(name(effect.pcId), effect.pcId, effect.token)
                SessionEffect.CancelAsk -> notices.cancelAsk()
                is SessionEffect.Open -> {
                    val current = share ?: return on(SessionEvent.OpenFailed(effect.gen, false))
                    wake.acquire()
                    try {
                        current.send(effect.want, effect.gen)
                    } catch (e: Exception) {
                        Log.i(SCREEN_TAG, "open failed ${e.javaClass.simpleName}")
                        on(SessionEvent.OpenFailed(effect.gen, false))
                    }
                }
                SessionEffect.Close -> if (pause) {
                    share?.pause()
                } else {
                    share?.release()
                    share = null
                    if (wake.isHeld) wake.release()
                }
                is SessionEffect.Wait -> handler.postDelayed({ on(SessionEvent.WaitOver(effect.gen)) }, SESSION_WAIT_MS)
            }
        } catch (e: Exception) {
            Log.w(SCREEN_TAG, "effect failed ${e.javaClass.simpleName}")
        }
    }
}
