package dev.anyleap.companion.platform

import android.content.Context
import android.media.projection.MediaProjection
import android.net.wifi.WifiManager
import android.os.Handler
import android.os.HandlerThread
import android.os.ParcelFileDescriptor
import android.os.PowerManager
import android.os.SystemClock
import android.util.Log
import dev.anyleap.companion.BuildConfig
import dev.anyleap.companion.data.CONTROL_MIME
import dev.anyleap.companion.data.DIRECT_CONTROL_MIME
import dev.anyleap.companion.data.DIRECT_VIDEO_MIME
import dev.anyleap.companion.data.InputGate
import dev.anyleap.companion.data.MirrorFeed
import dev.anyleap.companion.data.MirrorWant
import dev.anyleap.companion.data.PacketWriter
import dev.anyleap.companion.data.SESSION_WAIT_MS
import dev.anyleap.companion.data.ScreenAsk
import dev.anyleap.companion.data.Session
import dev.anyleap.companion.data.SessionEffect
import dev.anyleap.companion.data.SessionEvent
import dev.anyleap.companion.data.SessionState
import dev.anyleap.companion.data.clipboardForwardAllowed
import dev.anyleap.companion.data.directEndpoint
import dev.anyleap.companion.data.mirrorRefusal
import dev.anyleap.companion.data.owner
import dev.anyleap.companion.data.pauses
import dev.anyleap.companion.data.soundAttachAllowed
import java.net.Socket
import java.security.SecureRandom
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import uniffi.anyleap_proto.DirectTarget
import uniffi.anyleap_proto.ScreenInput
import uniffi.anyleap_proto.ScreenWant

/**
 * The one screen session of the process. It follows the camera's rules; what differs is here. A
 * session takes one of two ways: with Android's consent (SPEC-43), whose projection is kept while
 * the session waits and released when it ends, or through the phone helper (SPEC-45), where each
 * stream has a mirror server of its own.
 */
class ScreenControl(
    private val context: Context,
    private val port: () -> RequestPort,
    private val pcName: (pcId: String) -> String?,
    /** Whether the user lets this PC control the phone, as stored right now. */
    private val mayControl: (pcId: String) -> Boolean,
    /** Text copied on the phone during a mirror it may control, for its owning PC. */
    private val sendClipboard: (pcId: String, text: String) -> Unit = { _, _ -> },
    /** Null in a build without the phone helper. */
    private val helper: () -> HelperControl?,
) {
    private val session = Session<ScreenAsk>(SystemClock::elapsedRealtime)
    private val mutableState = MutableStateFlow<SessionState<ScreenAsk>>(SessionState.Idle)
    val state: StateFlow<SessionState<ScreenAsk>> = mutableState

    private val handler = Handler(HandlerThread("screen").apply { start() }.looper)
    private val notices by lazy { ScreenNotices(context) }
    private val random = SecureRandom()

    /** The consent in use, on the screen thread only. */
    private var share: ScreenEncoder? = null

    /** A consent was given and is not released yet: that session goes on that way. */
    @Volatile
    private var projected = false

    // The helper's way, on the screen thread only: the stream's source, the pipe's end for Rust,
    // the request and opening it serves, and the PC named in the notice.
    private val lock = Any()
    private var feed: MirrorFeed? = null
    private var readEnd: ParcelFileDescriptor? = null
    private var mirrored: ULong? = null
    private var mirrorGen = 0
    private var mirrorPc: String? = null
    private var mirrorControl = false
    private var mirrorSound = false
    private var soundAttached = false
    private var soundAttachSeq = 0
    private var mirrorGate: InputGate? = null

    /** Where the input of the stream that takes it goes; read on the link's thread. */
    private class Route(val request: ULong, val gate: InputGate, val feed: MirrorFeed)

    @Volatile
    private var route: Route? = null

    /** Held while waiting too: the wait's timer stands still while the phone sleeps. */
    private val wake by lazy {
        context.getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "anyleap:screen").apply { setReferenceCounted(false) }
    }

    /**
     * While pictures of the helper's way go to a window the screen stays on, dimmed, as with a
     * projection. Nothing wakes a screen that is off.
     */
    @Suppress("DEPRECATION") // There is no activity whose window could be kept on.
    private val bright by lazy {
        context.getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.SCREEN_DIM_WAKE_LOCK, "anyleap:screen-on").apply { setReferenceCounted(false) }
    }

    @Suppress("DEPRECATION") // From Android 14 on the system makes this the low-latency mode.
    private val wifi by lazy {
        context.getSystemService(WifiManager::class.java)
            .createWifiLock(WifiManager.WIFI_MODE_FULL_LOW_LATENCY, "anyleap:screen").apply { setReferenceCounted(false) }
    }

    @Synchronized
    fun on(event: SessionEvent<ScreenAsk>) {
        val effects = session.on(event)
        mutableState.value = session.state
        val pause = pauses(effects)
        // Posted inside the lock, so effects keep the order of the events.
        if (effects.isNotEmpty()) handler.post { effects.forEach { run(it, pause) } }
    }

    /** A PC asks. The token tells this question's notification from an older one. */
    @Synchronized
    fun asked(pcId: String, request: ULong, want: ScreenWant, retry: Boolean) {
        // The PC takes Android's way now: what the helper showed it ends first.
        val live = state.value.let { it is SessionState.Running || it is SessionState.Waiting }
        if (!projected && live && state.value.owner == pcId) on(SessionEvent.Ended(pcId))
        ask(pcId, request, ScreenAsk(want, helper = false), retry)
    }

    /** A PC asks for the screen through the helper. `Gone` sends it Android's way. */
    @Synchronized
    fun askedMirror(
        pcId: String,
        request: ULong,
        want: ScreenWant,
        retry: Boolean,
        sound: Boolean,
        stayAwake: Boolean = false,
        showTouches: Boolean = false,
        screenOff: Boolean = false,
        direct: DirectTarget? = null,
    ) {
        val ready = helper()?.ready == true
        val refusal = mirrorRefusal(ready, retry, state.value, pcId, projected, session.refuses(pcId))
        if (refusal == null) {
            // Sound only comes with a helper that carries it; a build without one asks none.
            val audio = sound && BuildConfig.HELPER
            val control = mayControl(pcId)
            return ask(
                pcId,
                request,
                ScreenAsk(
                    want,
                    helper = true,
                    control = control,
                    sound = audio,
                    stayAwake = stayAwake,
                    showTouches = showTouches,
                    screenOff = screenOff && control,
                    direct = direct,
                ),
                retry,
            )
        }
        Log.i(SCREEN_TAG, "answer ${refusal.javaClass.simpleName}")
        // Not from the link's thread.
        handler.post { port().answerNot(request, refusal) }
    }

    /**
     * Whether this PC may attach sound to its running helper mirror (SPEC-50): only the exact
     * owner of that session, and only when the mirror was started with sound.
     */
    fun mayAttachSound(pcId: String): Boolean = synchronized(lock) {
        soundAttachAllowed(
            mirrorPc, pcId, mirrorSound && feed != null,
            state.value.let { it is SessionState.Running || it is SessionState.Waiting },
        )
    }

    /**
     * Takes the one sound attachment of this mirror; null when none is free. The reservation is
     * made under the lock, the helper I/O runs outside it, and the reservation is checked again
     * afterwards in case the mirror closed or changed while it ran.
     */
    fun claimSoundAttach(pcId: String, open: () -> java.net.Socket?): java.net.Socket? {
        val seq: Int
        val whichFeed: MirrorFeed?
        synchronized(lock) {
            if (soundAttached || !soundAttachAllowed(
                    mirrorPc, pcId, mirrorSound && feed != null,
                    state.value.let { it is SessionState.Running || it is SessionState.Waiting },
                )
            ) return null
            soundAttached = true
            seq = ++soundAttachSeq
            whichFeed = feed
        }
        fun release() = synchronized(lock) {
            if (soundAttachSeq == seq) {
                soundAttached = false
                soundAttachSeq++
            }
        }
        val socket = try {
            open()
        } catch (e: Exception) {
            release()
            throw e
        }
        if (socket == null) {
            release()
            return null
        }
        val kept = synchronized(lock) {
            val ok = soundAttachSeq == seq && feed === whichFeed && mirrorSound && mirrorPc == pcId &&
                state.value.let { it is SessionState.Running || it is SessionState.Waiting }
            if (!ok && soundAttachSeq == seq) {
                soundAttached = false
                soundAttachSeq++
            }
            ok
        }
        if (!kept) {
            runCatching { socket.close() }
            return null
        }
        return socket
    }

    /** The sound attachment ended (socket closed). */
    fun soundDetached() = synchronized(lock) {
        soundAttached = false
    }

    /** Whether a sound attaches to this PC's mirror (so an Audio only start is refused). */
    fun soundActiveOrPending(): Boolean = synchronized(lock) {
        mirrorSound && feed != null &&
            state.value.let { it is SessionState.Running || it is SessionState.Waiting }
    }

    private fun ask(pcId: String, request: ULong, want: ScreenAsk, retry: Boolean) {
        // A session without a question needs its notice, which has the Stop.
        val canAsk = if (want.control) notices.canShow() else notices.canAsk()
        on(SessionEvent.Asked(pcId, request, want, random.nextInt(), canAsk, retry, allowed = want.control))
    }

    /** One input of a PC, on the link's thread. Neither it nor what it holds is logged. */
    fun input(request: ULong, input: ScreenInput) {
        val to = route?.takeIf { it.request == request } ?: return
        to.gate.line(input)?.let(to.feed::send)
    }

    /** The permission of this PC is off: its session that could control ends, like Stop. */
    fun controlOff(pcId: String) {
        handler.post {
            val ends = synchronized(lock) { mirrorPc == pcId && mirrorControl }
            if (ends) on(SessionEvent.Stop)
        }
    }

    /** The helper's question: the tap alone allows it, Android asks nothing. */
    fun askingHelper(pcId: String, token: Int) =
        state.value.let { it is SessionState.Asking && it.pcId == pcId && it.token == token && it.want.helper }

    /** The stream of [request] is behind: a still screen sends a key frame only when asked. */
    fun behind(request: ULong) {
        handler.post {
            if (request == mirrored) synchronized(lock) { feed }?.keyFrame()
        }
    }

    /** The stream of [request] ended without its source: the session waits for the PC. */
    fun lost(request: ULong) {
        handler.post { if (request == mirrored) on(SessionEvent.Broke(mirrorGen)) }
    }

    /** The notice was swiped away: it stays while the screen is seen. */
    fun showNotice() {
        handler.post {
            val info = synchronized(lock) {
                mirrorPc?.let { Triple(it, mirrorControl, mirrorSound) }
            }
            info?.let { (owner, control, sound) ->
                notices.mirror(name(owner), state.value is SessionState.Waiting, control, sound)
            }
        }
    }

    fun name(pcId: String): String = pcName(pcId) ?: "a paired PC"

    fun asking(pcId: String, token: Int) =
        state.value.let { it is SessionState.Asking && it.pcId == pcId && it.token == token }

    /**
     * The user agreed to Android's question. [take] turns the consent into a projection and runs
     * only while that question is still asked: afterwards nothing can be shared with it.
     */
    @Synchronized
    fun granted(pcId: String, token: Int, take: () -> MediaProjection?) {
        if (!asking(pcId, token) || askingHelper(pcId, token)) return
        val projection = try {
            take()
        } catch (e: Exception) {
            Log.i(SCREEN_TAG, "consent refused ${e.javaClass.simpleName}")
            null
        }
        if (projection == null) return on(SessionEvent.Ended(pcId))
        projected = true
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
            projected = false
            null
        }
    }

    /** Android ended the projection, in whatever state: the stream ends cleanly, and the session. */
    private fun stopped(which: ScreenEncoder) {
        if (which !== share) return
        which.release()
        share = null
        projected = false
        // A question for a new session is left alone.
        on(SessionEvent.SystemStopped)
    }

    private fun openMirror(gen: Int, ask: ScreenAsk) {
        closeFeed()
        val source = helper() ?: return on(SessionEvent.OpenFailed(gen, false))
        val want = ask.want
        val pc = state.value.owner
        // Switched off between the request and this opening.
        if (ask.control && pc != null && !mayControl(pc)) return on(SessionEvent.Stop)
        val gate = if (ask.control && pc != null) {
            InputGate(SystemClock::elapsedRealtime, { mayControl(pc) })
        } else {
            null
        }
        synchronized(lock) {
            mirrorGen = gen
            mirrorPc = pc
            mirrorControl = ask.control
            mirrorSound = ask.sound
            soundAttached = false
            mirrorGate = gate
        }
        val wantNow = MirrorWant(
            want.maxSide.toInt(),
            want.fps.toInt(),
            want.bitRate.toInt(),
            ask.sound,
            stayAwake = ask.stayAwake,
            showTouches = ask.showTouches,
            screenOff = ask.screenOff && ask.control,
            control = ask.control,
        )
        val (read, write) = ParcelFileDescriptor.createPipe()
        readEnd = read
        wake.acquire()
        val directTarget = ask.direct
        val directOwner = pc
        val openDirect: (() -> Socket?)? = if (directTarget != null && directOwner != null) {
            val target = directTarget
            val owner = directOwner
            val attempt: () -> Socket? = {
                val peer = runCatching { port().directPeer(owner) }.getOrNull()
                directEndpoint(target, peer)?.let { endpoint ->
                    source.openDirectMirror(endpoint, wantNow)
                }
            }
            attempt
        } else {
            null
        }
        lateinit var opening: MirrorFeed
        opening = MirrorFeed(
            open = { source.openScreen(wantNow) },
            writer = PacketWriter(ParcelFileDescriptor.AutoCloseOutputStream(write), { on(SessionEvent.Broke(gen)) }),
            awake = ::keepOn,
            onOpened = { on(SessionEvent.Opened(gen)) },
            onEnd = { opened -> handler.post { mirrorEnded(opening, gen, opened) } },
            openDirect = openDirect,
            clipboard = { text -> clipboardFromPhone(opening, gen, text) },
        )
        synchronized(lock) { feed = opening }
        opening.start()
        val info = synchronized(lock) { mirrorPc?.let { Triple(it, mirrorControl, mirrorSound) } }
        info?.let { (owner, control, sound) ->
            notices.mirror(name(owner), waiting = false, control = control, sound = sound)
        }
    }

    /** A clipboard change seen by the helper, passed on only to the owning PC with control. */
    private fun clipboardFromPhone(which: MirrorFeed, gen: Int, text: String) {
        handler.post {
            val (current, control, owner) = synchronized(lock) {
                Triple(which === feed && gen == mirrorGen, mirrorControl, mirrorPc)
            }
            if (!current) return@post
            val running = state.value as? SessionState.Running ?: return@post
            if (running.gen != gen) return@post
            val pc = running.pcId
            if (!clipboardForwardAllowed(control, true, owner, pc, mayControl(pc))) return@post
            sendClipboard(pc, text)
        }
    }

    /** The helper or its server ended the stream, or never began it. */
    private fun mirrorEnded(which: MirrorFeed, gen: Int, opened: Boolean) {
        if (!synchronized(lock) { which === feed }) return
        helper()?.lookAgain()
        val pc = (state.value as? SessionState.Running)?.takeIf { it.gen == gen }?.pcId ?: return
        // After pictures the end is clean: nobody stopped the PC, and nothing is refused.
        on(if (opened) SessionEvent.Ended(pc) else SessionEvent.OpenFailed(gen, false))
    }

    private fun keepOn(on: Boolean) {
        if (on) {
            bright.acquire()
            wifi.acquire()
        } else {
            if (bright.isHeld) bright.release()
            if (wifi.isHeld) wifi.release()
        }
    }

    /** Ends the helper's stream, which ends its server and lets the screen go off. */
    private fun closeFeed() {
        route = null
        val old = synchronized(lock) {
            val current = feed
            feed = null
            mirrorSound = false
            soundAttached = false
            current
        }
        old?.close()
        runCatching { readEnd?.close() }
        readEnd = null
        mirrored = null
    }

    private fun run(effect: SessionEffect<ScreenAsk>, pause: Boolean) {
        try {
            when (effect) {
                is SessionEffect.Answer -> {
                    Log.i(SCREEN_TAG, "answer ${effect.why.javaClass.simpleName}")
                    port().answerNot(effect.request, effect.why)
                }
                is SessionEffect.Stream -> {
                    val currentFeed = synchronized(lock) { feed }
                    if (currentFeed != null && currentFeed.isDirect) {
                        // Pictures travel over the PC's direct TLS connection (SPEC-52); the loopback
                        // socket only carries clipboard notes and the end of the session.
                        readEnd?.let { runCatching { it.close() } }
                        readEnd = null
                        route = null
                        mirrored = effect.request
                        val control = synchronized(lock) { mirrorControl }
                        Log.i(SCREEN_TAG, "stream begins direct")
                        port().answerBytes(
                            effect.request,
                            ByteArray(0),
                            if (control) DIRECT_CONTROL_MIME else DIRECT_VIDEO_MIME,
                        )
                    } else {
                        val hasFeed = currentFeed != null
                        val end = if (!hasFeed) {
                            share?.takeReadEnd()
                        } else {
                            mirrored = effect.request
                            readEnd?.detachFd().also { readEnd = null }
                        }
                        end?.let {
                            Log.i(SCREEN_TAG, "stream begins")
                            // Before the answer: the PC's first input may follow it at once.
                            val (source, gate) = synchronized(lock) { feed to mirrorGate }
                            if (source != null && gate != null) route = Route(effect.request, gate, source)
                            port().answerFile(effect.request, it, null, if (route == null) "video/h264" else CONTROL_MIME)
                        }
                    }
                }
                is SessionEffect.Notify -> {
                    val sound = (state.value as? SessionState.Asking)?.want?.sound ?: false
                    notices.ask(name(effect.pcId), effect.pcId, effect.token, sound)
                }
                SessionEffect.CancelAsk -> notices.cancelAsk()
                is SessionEffect.Open -> if (effect.want.helper) {
                    openMirror(effect.gen, effect.want)
                } else {
                    val current = share ?: return on(SessionEvent.OpenFailed(effect.gen, false))
                    wake.acquire()
                    try {
                        current.send(effect.want.want, effect.gen)
                    } catch (e: Exception) {
                        Log.i(SCREEN_TAG, "open failed ${e.javaClass.simpleName}")
                        on(SessionEvent.OpenFailed(effect.gen, false))
                    }
                }
                SessionEffect.Close -> {
                    closeFeed()
                    if (pause) {
                        share?.pause()
                        val info = synchronized(lock) {
                            mirrorPc?.let { Triple(it, mirrorControl, mirrorSound) }
                        }
                        info?.let { (owner, control, sound) ->
                            notices.mirror(name(owner), waiting = true, control = control, sound = sound)
                        }
                    } else {
                        share?.release()
                        share = null
                        projected = false
                        synchronized(lock) { mirrorPc = null }
                        notices.cancelMirror()
                        if (wake.isHeld) wake.release()
                    }
                }
                is SessionEffect.Wait -> handler.postDelayed({ on(SessionEvent.WaitOver(effect.gen)) }, SESSION_WAIT_MS)
            }
        } catch (e: Exception) {
            Log.w(SCREEN_TAG, "effect failed ${e.javaClass.simpleName}")
        }
    }
}
