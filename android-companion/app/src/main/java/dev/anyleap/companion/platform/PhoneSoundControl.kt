package dev.anyleap.companion.platform

import android.content.Context
import android.net.wifi.WifiManager
import android.os.Handler
import android.os.HandlerThread
import android.os.ParcelFileDescriptor
import android.os.PowerManager
import android.os.Process
import android.os.SystemClock
import android.util.Log
import dev.anyleap.companion.BuildConfig
import dev.anyleap.companion.data.DIRECT_MEDIA_MAGIC_BYTES
import dev.anyleap.companion.data.SoundEffect
import dev.anyleap.companion.data.SoundEvent
import dev.anyleap.companion.data.SoundSession
import dev.anyleap.companion.data.SoundState
import dev.anyleap.companion.data.directEndpoint
import java.net.Socket
import java.security.SecureRandom
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import uniffi.anyleap_proto.DirectTarget
import uniffi.anyleap_proto.TransferAnswer

private const val PHONE_SOUND_TAG = "AnyLeapPhoneSound"

/**
 * The phone's sound sent to a PC without `adb` (SPEC-50): alone (Audio only) or attached to
 * the helper mirror of that PC (Mirror or Show screen). One outgoing sound at a time; it and
 * PC sound played on this phone exclude each other. Raw PCM stays untouched: the helper socket
 * is passed to Rust through a pipe. No sound content is logged.
 */
class PhoneSoundControl(
    private val context: Context,
    private val port: () -> RequestPort,
    private val pcName: (pcId: String) -> String?,
    private val mayHear: (pcId: String) -> Boolean,
    private val persistHear: (pcId: String) -> Unit,
    private val pcSoundBusy: () -> Boolean,
    private val screen: () -> ScreenControl,
    private val helper: () -> HelperControl?,
) {
    private val session = SoundSession(SystemClock::elapsedRealtime)
    private val mutableState = MutableStateFlow<SoundState>(SoundState.Idle)
    val state: StateFlow<SoundState> = mutableState

    private val handler = Handler(HandlerThread("phone-sound").apply { start() }.looper)
    private val notices by lazy { SoundNotices(context) }
    private val random = SecureRandom()
    private val mirrorRequests: MutableSet<ULong> = ConcurrentHashMap.newKeySet()
    /** Direct targets of requests that have not started yet (SPEC-52). */
    private val directTargets: MutableMap<ULong, DirectTarget> = ConcurrentHashMap()
    @Volatile
    private var active: Active? = null

    private val wake by lazy {
        context.getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "anyleap:phone-sound").apply { setReferenceCounted(false) }
    }
    private val wifi by lazy {
        @Suppress("DEPRECATION")
        context.getSystemService(WifiManager::class.java)
            .createWifiLock(WifiManager.WIFI_MODE_FULL_LOW_LATENCY, "anyleap:phone-sound").apply { setReferenceCounted(false) }
    }

    @Synchronized
    fun on(event: SoundEvent) {
        if (event is SoundEvent.Gone) {
            mirrorRequests.remove(event.request)
            directTargets.remove(event.request)
        }
        val effects = session.on(event)
        mutableState.value = session.state
        if (effects.isNotEmpty()) handler.post { effects.forEach(::run) }
    }

    /** Audio only for one PC: per-PC right, or one question per start. */
    fun asked(pcId: String, request: ULong, retry: Boolean, direct: DirectTarget? = null) {
        if (!BuildConfig.HELPER || helper() == null) {
            port().answerNot(request, TransferAnswer.Gone)
            return
        }
        if (pcSoundBusy() || screen().soundActiveOrPending()) {
            port().answerNot(request, TransferAnswer.Busy)
            return
        }
        if (direct != null) directTargets[request] = direct
        on(SoundEvent.Asked(pcId, request, random.nextInt(), mayHear(pcId), notices.canAsk(), retry))
    }

    /** Sound attached to this PC's running helper mirror; validated on the phone. */
    fun askedAttached(pcId: String, request: ULong, retry: Boolean, direct: DirectTarget? = null) {
        if (!BuildConfig.HELPER || helper() == null) {
            port().answerNot(request, TransferAnswer.Gone)
            return
        }
        if (pcSoundBusy()) {
            port().answerNot(request, TransferAnswer.Busy)
            return
        }
        if (!screen().mayAttachSound(pcId)) {
            port().answerNot(request, TransferAnswer.NotAllowed)
            return
        }
        if (direct != null) directTargets[request] = direct
        mirrorRequests += request
        on(SoundEvent.Asked(pcId, request, random.nextInt(), allowed = true, canAsk = false, retry))
    }

    /** Turning **May send this phone's sound to this PC** off ends Audio only at once. */
    fun hearRevoked(pcId: String) {
        // An attached mirror sound belongs to the control right, not to this one.
        if (active?.let { it.mirror && it.pcId == pcId } == true) return
        on(SoundEvent.PermissionRevoked(pcId))
    }

    fun name(pcId: String): String = pcName(pcId) ?: "a linked PC"

    /** Another sound source of this phone is active or asking. */
    fun busy(): Boolean = mutableState.value !is SoundState.Idle || active != null

    /** Another PC's sound or Audio only is active when [pcId] asks for its mirror's sound. */
    fun busyForMirror(pcId: String): Boolean =
        busy() && !(active?.mirror == true && active?.pcId == pcId)

    private fun acquireLocks() {
        if (!wake.isHeld) wake.acquire()
        if (!wifi.isHeld) wifi.acquire()
    }

    private fun releaseLocks() {
        if (wake.isHeld) wake.release()
        if (wifi.isHeld) wifi.release()
    }

    private fun run(effect: SoundEffect) {
        try {
            when (effect) {
                is SoundEffect.Answer -> {
                    mirrorRequests.remove(effect.request)
                    directTargets.remove(effect.request)
                    Log.i(PHONE_SOUND_TAG, "answer ${effect.why.javaClass.simpleName}")
                    port().answerNot(effect.request, effect.why)
                }
                is SoundEffect.NotifyAsk -> notices.askPhoneSound(name(effect.pcId), effect.pcId, effect.token)
                SoundEffect.CancelAsk -> notices.cancelPhoneSoundAsk()
                is SoundEffect.PersistAllowed -> persistHear(effect.pcId)
                is SoundEffect.StartAudio -> start(effect, mirrorRequests.remove(effect.request) == true)
                is SoundEffect.PauseAudio -> Unit
                is SoundEffect.StopAudio -> {
                    stopActive()
                    if (!effect.holdLocksForWait) releaseLocks()
                }
                is SoundEffect.Wait -> handler.postDelayed({ on(SoundEvent.WaitOver(effect.gen)) }, effect.ms)
            }
        } catch (e: Exception) {
            Log.w(PHONE_SOUND_TAG, "effect failed ${e.javaClass.simpleName}")
        }
    }

    private fun start(effect: SoundEffect.StartAudio, mirror: Boolean) {
        stopActive()
        acquireLocks()
        var socket: Socket? = null
        var write: ParcelFileDescriptor? = null
        var fd = -1
        var answered = false
        var attached = false
        var entry: Active? = null
        var usedDirect = false
        try {
            val target = directTargets.remove(effect.request)
            val endpoint = if (target != null) {
                val peer = runCatching { port().directPeer(effect.pcId) }.getOrNull()
                directEndpoint(target, peer)
            } else {
                null
            }
            if (mirror) {
                var openedDirect = false
                socket = screen().claimSoundAttach(effect.pcId) {
                    val directSocket = endpoint?.let { helper()?.openDirectMirrorAudio(it) }
                    if (directSocket != null) {
                        openedDirect = true
                        directSocket
                    } else {
                        helper()?.openMirrorAudio()
                    }
                }
                usedDirect = socket != null && openedDirect
            } else {
                val directSocket = endpoint?.let { helper()?.openDirectSound(it) }
                if (directSocket != null) {
                    socket = directSocket
                    usedDirect = true
                } else {
                    socket = helper()?.openSound()
                }
            }
            val openSocket = socket
            if (openSocket == null) {
                releaseLocks()
                runCatching { port().answerNot(effect.request, TransferAnswer.Failed) }
                on(SoundEvent.AudioStartFailed(effect.gen))
                return
            }
            attached = mirror
            if (usedDirect) {
                val started = Active(effect.pcId, effect.gen, openSocket, null, mirror, direct = true) { gen ->
                    if (active?.gen == gen) on(SoundEvent.StreamEnded(gen))
                }
                active = started
                entry = started
                // The Helper already streams on the PC's direct TLS connection (SPEC-52).
                port().answerBytes(effect.request, DIRECT_MEDIA_MAGIC_BYTES, "audio/pcm")
                answered = true
                started.start()
            } else {
                val (read, writeEnd) = ParcelFileDescriptor.createPipe()
                write = writeEnd
                fd = read.detachFd()
                val started = Active(effect.pcId, effect.gen, openSocket, writeEnd, mirror, direct = false) { gen ->
                    if (active?.gen == gen) on(SoundEvent.StreamEnded(gen))
                }
                active = started
                entry = started
                // Before the answer: the PC may read the stream at once.
                port().answerFile(effect.request, fd, null, "audio/pcm")
                answered = true
                fd = -1
                started.start()
            }
        } catch (e: Exception) {
            Log.w(PHONE_SOUND_TAG, "start failed ${e.javaClass.simpleName}")
            runCatching { entry?.stop() }
            if (active === entry) active = null
            runCatching { socket?.close() }
            runCatching { write?.close() }
            if (!answered && fd >= 0) runCatching { ParcelFileDescriptor.adoptFd(fd).close() }
            if (attached) screen().soundDetached()
            releaseLocks()
            if (!answered) runCatching { port().answerNot(effect.request, TransferAnswer.Failed) }
            on(SoundEvent.AudioStartFailed(effect.gen))
        }
    }

    private fun stopActive() {
        val now = active ?: return
        active = null
        val mirror = now.mirror
        now.stop()
        if (mirror) screen().soundDetached()
    }

    private class Active(
        val pcId: String,
        val gen: Int,
        private val socket: Socket,
        private val write: ParcelFileDescriptor?,
        val mirror: Boolean,
        private val direct: Boolean,
        private val ended: (Int) -> Unit,
    ) {
        private val running = AtomicBoolean(true)
        private var thread: Thread? = null

        fun start() {
            thread = Thread(::loop, "phone-sound-out").apply { start() }
        }

        fun stop() {
            if (!running.getAndSet(false)) return
            runCatching { socket.close() }
            runCatching { write?.close() }
            runCatching { thread?.join(500) }
        }

        private fun loop() {
            try {
                Process.setThreadPriority(Process.THREAD_PRIORITY_AUDIO)
                val input = socket.getInputStream()
                if (direct) {
                    // The Helper streams directly to the PC (SPEC-52); this loopback connection
                    // only reports when that stream ends (PC Stop closes TLS and the Helper's app).
                    val discard = ByteArray(64)
                    while (running.get()) {
                        val n = input.read(discard)
                        if (n < 0) break
                    }
                    return
                }
                val out = ParcelFileDescriptor.AutoCloseOutputStream(write ?: return)
                val buffer = ByteArray(16 * 1024)
                while (running.get()) {
                    val n = input.read(buffer)
                    if (n < 0) break
                    if (n == 0) continue
                    out.write(buffer, 0, n)
                }
                out.flush()
            } catch (e: Exception) {
                // An end like any other: close the pipe and tell the session.
            } finally {
                runCatching { write?.close() }
                runCatching { socket.close() }
                if (running.getAndSet(false)) ended(gen)
            }
        }
    }
}
