package dev.anyleap.companion.platform

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.net.wifi.WifiManager
import android.os.Handler
import android.os.HandlerThread
import android.os.ParcelFileDescriptor
import android.os.PowerManager
import android.os.SystemClock
import android.util.Log
import dev.anyleap.companion.data.MicEffect
import dev.anyleap.companion.data.MicEvent
import dev.anyleap.companion.data.MicSession
import dev.anyleap.companion.data.MicState
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow

/**
 * The phone's microphone sent to one PC over the Companion (SPEC-51). Capture runs in
 * [MicService] (type microphone); raw PCM (48 kHz, stereo 16-bit LE) is written into a pipe
 * handed to Rust through `answerFile`. Logs hold counts, states and result codes only: never
 * audio content.
 */
class MicControl(
    private val context: Context,
    private val port: () -> RequestPort,
    private val pcName: (pcId: String) -> String?,
    private val mayUseMic: (pcId: String) -> Boolean,
    private val persistMic: (pcId: String) -> Unit,
) {
    private val session = MicSession(SystemClock::elapsedRealtime)
    private val mutableState = MutableStateFlow<MicState>(MicState.Idle)
    val state: StateFlow<MicState> = mutableState

    private val handler = Handler(HandlerThread("phone-mic").apply { start() }.looper)
    private val notices by lazy { MicNotices(context) }

    // Handler thread only.
    private var active: Active? = null

    private val wake by lazy {
        context.getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "anyleap:mic").apply { setReferenceCounted(false) }
    }
    private val wifi by lazy {
        @Suppress("DEPRECATION") // From Android 14 on the system makes this the low-latency mode.
        context.getSystemService(WifiManager::class.java)
            .createWifiLock(WifiManager.WIFI_MODE_FULL_LOW_LATENCY, "anyleap:mic").apply { setReferenceCounted(false) }
    }

    @Synchronized
    fun on(event: MicEvent) {
        val effects = session.on(event)
        mutableState.value = session.state
        if (effects.isNotEmpty()) handler.post { effects.forEach(::run) }
    }

    /** A PC asks for the microphone. */
    fun asked(pcId: String, request: ULong, retry: Boolean) =
        on(MicEvent.Asked(pcId, request, mayUseMic(pcId), notices.canAsk(), retry))

    /** Turning **May use this phone's microphone** off ends that PC's session at once. */
    fun revoked(pcId: String) = on(MicEvent.PermissionRevoked(pcId))

    /** Another sound session excludes the microphone. */
    fun busy(): Boolean = mutableState.value !is MicState.Idle

    fun name(pcId: String): String = pcName(pcId) ?: "a paired PC"

    /** Called on the main thread by [MicService] once it is in the foreground. */
    fun serviceStarted(gen: Int) {
        handler.post { openCapture(gen) }
    }

    /** Called on the main thread by [MicService] when it could not become a microphone service. */
    fun serviceRefused(pcId: String? = null, token: Int = 0) {
        handler.post {
            when (val s = mutableState.value) {
                is MicState.Starting -> on(MicEvent.StartFailed(s.gen, background = true))
                // The user tapped Allow, but the service could not start (RECORD_AUDIO revoked):
                // close the question instead of leaving it up until the PC gives up.
                is MicState.Asking -> if (pcId != null && s.pcId == pcId && s.token == token) {
                    on(MicEvent.Declined(pcId, token))
                }
                else -> Unit
            }
        }
    }

    private fun acquireLocks() {
        if (!wake.isHeld) wake.acquire()
        if (!wifi.isHeld) wifi.acquire()
    }

    private fun releaseLocks() {
        if (wake.isHeld) wake.release()
        if (wifi.isHeld) wifi.release()
    }

    private fun run(effect: MicEffect) {
        try {
            when (effect) {
                is MicEffect.Answer -> {
                    Log.i(MIC_TAG, "answer ${effect.why.javaClass.simpleName}")
                    port().answerNot(effect.request, effect.why)
                }
                is MicEffect.Stream -> {
                    val fd = active?.takeReadFd()
                    if (fd == null || fd < 0) {
                        Log.w(MIC_TAG, "stream for nothing")
                    } else {
                        Log.i(MIC_TAG, "stream begins")
                        port().answerFile(effect.request, fd, null, "audio/pcm")
                    }
                }
                is MicEffect.Ask -> notices.ask(name(effect.pcId), effect.pcId, effect.token, effect.rightOn)
                MicEffect.CancelAsk -> notices.cancelAsk()
                is MicEffect.PersistAllowed -> persistMic(effect.pcId)
                is MicEffect.Start -> start(effect)
                is MicEffect.Stop -> stopCapture(releaseLocks = !effect.holdLocksForWait)
                is MicEffect.Wait -> handler.postDelayed({ on(MicEvent.WaitOver(effect.gen)) }, effect.ms)
            }
        } catch (e: Exception) {
            Log.w(MIC_TAG, "effect failed ${e.javaClass.simpleName}")
        }
    }

    private fun start(effect: MicEffect.Start) {
        stopCapture()
        val read: ParcelFileDescriptor
        val write: ParcelFileDescriptor
        try {
            val pipe = ParcelFileDescriptor.createPipe()
            read = pipe[0]
            write = pipe[1]
        } catch (e: Exception) {
            Log.w(MIC_TAG, "pipe failed ${e.javaClass.simpleName}")
            fail(effect.gen, background = false)
            return
        }
        active = Active(effect.gen, read, write)
        acquireLocks()
        if (context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            // The right is on (or a start came in the background): one tap can ask for the
            // permission and start the service.
            Log.i(MIC_TAG, "record permission missing")
            fail(effect.gen, background = true)
            return
        }
        if (MicService.isAlive()) {
            // The service is already in front for this session (a tap's Allow started it,
            // or a retry while waiting): open the capture without a second start request.
            try {
                openCapture(effect.gen)
            } catch (e: Exception) {
                Log.w(MIC_TAG, "capture start failed ${e.javaClass.simpleName}")
                fail(effect.gen, background = false)
            }
        } else {
            try {
                MicService.start(context, effect.gen)
            } catch (e: Exception) {
                // Android 14 refuses a microphone service started from the background.
                Log.w(MIC_TAG, "service start refused ${e.javaClass.simpleName}")
                fail(effect.gen, background = true)
            }
        }
    }

    private fun fail(gen: Int, background: Boolean) {
        stopCapture()
        on(MicEvent.StartFailed(gen, background))
    }

    /** Opens the microphone for the start [gen] of the service that just reached the foreground. */
    private fun openCapture(gen: Int) {
        val entry = active ?: return
        if (entry.gen != gen) return
        val capture = MicCapture.open(entry.out) { on(MicEvent.Broke(gen)) }
        if (capture == null) {
            Log.w(MIC_TAG, "microphone unavailable")
            fail(gen, background = false)
            return
        }
        entry.capture = capture
        on(MicEvent.Opened(gen))
    }

    private fun stopCapture(releaseLocks: Boolean = true) {
        active?.stop()
        active = null
        if (releaseLocks) releaseLocks()
    }

    /** The open pipe and capture of one start; handler thread only. */
    private class Active(val gen: Int, read: ParcelFileDescriptor, write: ParcelFileDescriptor) {
        private val readPfd = read
        val out = ParcelFileDescriptor.AutoCloseOutputStream(write)
        @Volatile
        var capture: MicCapture? = null

        /** Hands the read end to Rust once; null if it was already handed over. */
        fun takeReadFd(): Int? = runCatching { readPfd.detachFd() }.getOrNull()

        fun stop() {
            capture?.stop()
            capture = null
            runCatching { out.close() }
            runCatching { readPfd.close() }
        }
    }
}
