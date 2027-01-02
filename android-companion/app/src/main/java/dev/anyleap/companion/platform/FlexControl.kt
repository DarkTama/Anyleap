package dev.anyleap.companion.platform

import android.content.ComponentName
import android.content.Context
import android.net.wifi.WifiManager
import android.os.Handler
import android.os.HandlerThread
import android.os.ParcelFileDescriptor
import android.os.PowerManager
import android.os.SystemClock
import android.util.Log
import dev.anyleap.companion.data.CONTROL_MIME
import dev.anyleap.companion.data.DIRECT_CONTROL_MIME
import dev.anyleap.companion.data.FlexAsk
import dev.anyleap.companion.data.FlexCommand
import dev.anyleap.companion.data.InputGate
import dev.anyleap.companion.data.MirrorFeed
import dev.anyleap.companion.data.PacketWriter
import dev.anyleap.companion.data.SESSION_WAIT_MS
import dev.anyleap.companion.data.Session
import dev.anyleap.companion.data.SessionEffect
import dev.anyleap.companion.data.SessionEvent
import dev.anyleap.companion.data.SessionState
import dev.anyleap.companion.data.clipboardForwardAllowed
import dev.anyleap.companion.data.directEndpoint
import dev.anyleap.companion.data.flexActRefusal
import dev.anyleap.companion.data.flexAppCommand
import dev.anyleap.companion.data.flexDoAnswer
import dev.anyleap.companion.data.isPortraitOnly
import dev.anyleap.companion.data.mirrorRefusal
import dev.anyleap.companion.data.owner
import dev.anyleap.companion.data.pauses
import java.net.Socket
import uniffi.anyleap_proto.DirectTarget
import uniffi.anyleap_proto.FlexAct
import uniffi.anyleap_proto.FlexWant
import uniffi.anyleap_proto.ScreenInput
import uniffi.anyleap_proto.TransferAnswer

/** The helper's task number, or null when it does not fit the `Int` the helper takes. */
internal fun flexTaskId(task: UInt): Int? = if (task > Int.MAX_VALUE.toUInt()) null else task.toInt()

/**
 * The one Flex through the phone helper (SPEC-45 §8 step 6), beside the screen's session. It
 * follows the same rules as a session, but never asks: only a PC that may control the phone gets
 * one, and the notice with its Stop says which. Its stream and input are as for a mirror.
 */
class FlexControl(
    private val context: Context,
    private val port: () -> RequestPort,
    private val pcName: (pcId: String) -> String?,
    /** Whether the user lets this PC control the phone, as stored right now. */
    private val mayControl: (pcId: String) -> Boolean,
    /** Text copied on the phone during a Flex it may control, for its owning PC. */
    private val sendClipboard: (pcId: String, text: String) -> Unit = { _, _ -> },
    /** Null in a build without the phone helper. */
    private val helper: () -> HelperControl?,
) {
    private val session = Session<FlexAsk>(SystemClock::elapsedRealtime)

    @Volatile
    private var state: SessionState<FlexAsk> = SessionState.Idle

    /** The session number of the Flex that [state] holds: what a command has to name. */
    private var live: UInt? = null

    private val handler = Handler(HandlerThread("flex").apply { start() }.looper)
    private val notices by lazy { ScreenNotices(context) }

    // On the flex thread only: the stream's source, the pipe's end for Rust, the request and
    // opening it serves, its gate, and the PC named in the notice.
    private var feed: MirrorFeed? = null
    private var readEnd: ParcelFileDescriptor? = null
    private var streamed: ULong? = null
    private var gen = 0
    private var gate: InputGate? = null
    private var pc: String? = null

    /** Where the input goes; read on the link's thread. */
    private class Route(val request: ULong, val gate: InputGate, val feed: MirrorFeed)

    @Volatile
    private var route: Route? = null

    /** Held while waiting too. The screen itself is left as it is: nothing wakes or unlocks it. */
    private val wake by lazy {
        context.getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "anyleap:flex").apply { setReferenceCounted(false) }
    }

    @Suppress("DEPRECATION") // From Android 14 on the system makes this the low-latency mode.
    private val wifi by lazy {
        context.getSystemService(WifiManager::class.java)
            .createWifiLock(WifiManager.WIFI_MODE_FULL_LOW_LATENCY, "anyleap:flex").apply { setReferenceCounted(false) }
    }

    @Synchronized
    fun on(event: SessionEvent<FlexAsk>) {
        val effects = session.on(event)
        state = session.state
        val pause = pauses(effects)
        // Posted inside the lock, so effects keep the order of the events.
        if (effects.isNotEmpty()) handler.post { effects.forEach { run(it, pause) } }
    }

    /** A PC asks for Flex. `Gone`: the helper is not there. */
    @Synchronized
    fun asked(
        pcId: String,
        request: ULong,
        number: UInt,
        want: FlexWant,
        retry: Boolean,
        direct: DirectTarget? = null,
    ) {
        val refusal = if (!mayControl(pcId)) {
            TransferAnswer.NotAllowed
        } else {
            mirrorRefusal(helper()?.ready == true, retry, state, pcId, projected = false, session.refuses(pcId))
        }
        if (refusal != null) {
            Log.i(SCREEN_TAG, "flex answer ${refusal.javaClass.simpleName}")
            // Not from the link's thread.
            handler.post { port().answerNot(request, refusal) }
            return
        }
        // A session without a question needs its notice, which has the Stop.
        on(SessionEvent.Asked(pcId, request, FlexAsk(number, want, direct), 0, notices.canShow(), retry, allowed = true))
        // Another PC's is busy and keeps its number.
        if (state.owner == pcId) live = number
    }

    /** A command of the PC: a word, or the JSON of the helper's answer. Blocks. */
    fun act(pcId: String, number: UInt, act: FlexAct): Served {
        // Asked before anything is read or looked up: a PC without the permission learns nothing.
        synchronized(this) { flexActRefusal(mayControl(pcId), state, pcId, live, number) }
            ?.let { return Served.Not(it) }
        val command = when (act) {
            is FlexAct.Home -> FlexCommand.Home(number)
            is FlexAct.Open -> flexAppCommand(
                number,
                act.`package`,
                launcherEntries(context).map { it.packageName to it.component },
                { portraitOnly(it) },
            ) ?: return Served.Not(TransferAnswer.NotAllowed)
            is FlexAct.Tasks -> FlexCommand.Tasks(number)
            is FlexAct.Switch -> FlexCommand.Switch(
                number,
                flexTaskId(act.task) ?: return Served.Not(TransferAnswer.Gone),
            )
            is FlexAct.Close -> FlexCommand.Close(
                number,
                flexTaskId(act.task) ?: return Served.Not(TransferAnswer.Gone),
            )
            is FlexAct.AllApps -> FlexCommand.AllApps(number)
            is FlexAct.Load -> FlexCommand.Load(number, act.memory)
        }
        // Asked last, right before it goes: the permission may have been switched off.
        synchronized(this) { flexActRefusal(mayControl(pcId), state, pcId, live, number) }
            ?.let { return Served.Not(it) }
        val said = helper()?.flexDo(command)
        return if (said?.startsWith("{") == true) {
            Served.Bytes(said.toByteArray(), "application/json")
        } else {
            Served.Not(flexDoAnswer(said))
        }
    }

    private fun portraitOnly(component: String): Boolean = runCatching {
        val name = ComponentName.unflattenFromString(component) ?: return@runCatching false
        isPortraitOnly(context.packageManager.getActivityInfo(name, 0).screenOrientation)
    }.getOrDefault(false)

    /** The PC closed its Flex. Another number ends nothing. */
    @Synchronized
    fun end(pcId: String, number: UInt) {
        if (state.owner == pcId && live == number) on(SessionEvent.Ended(pcId))
    }

    /** One input of a PC, on the link's thread. Neither it nor what it holds is logged. */
    fun input(request: ULong, input: ScreenInput) {
        val to = route?.takeIf { it.request == request } ?: return
        to.gate.line(input)?.let(to.feed::send)
    }

    /** The permission of this PC is off: its Flex ends, like Stop. */
    @Synchronized
    fun controlOff(pcId: String) {
        if (state.owner == pcId) on(SessionEvent.Stop)
    }

    fun behind(request: ULong) {
        handler.post { if (request == streamed) feed?.keyFrame() }
    }

    /** The stream of [request] ended without its source: the session waits for the PC. */
    fun lost(request: ULong) {
        handler.post { if (request == streamed) on(SessionEvent.Broke(gen)) }
    }

    /** The notice was swiped away: it stays while the Flex is there. */
    fun showNotice() {
        handler.post { pc?.let { notices.flex(name(it), state is SessionState.Waiting) } }
    }

    private fun name(pcId: String): String = pcName(pcId) ?: "a paired PC"

    private fun open(opening: Int, ask: FlexAsk) {
        closeFeed()
        val source = helper() ?: return on(SessionEvent.OpenFailed(opening, false))
        val owner = state.owner ?: return
        // Switched off between the request and this opening.
        if (!mayControl(owner)) return on(SessionEvent.Stop)
        gen = opening
        pc = owner
        gate = InputGate(SystemClock::elapsedRealtime, { mayControl(owner) }, flex = true)
        val (read, write) = ParcelFileDescriptor.createPipe()
        readEnd = read
        wake.acquire()
        val directTarget = ask.direct
        val openDirect: (() -> Socket?)? = if (directTarget != null) {
            val target = directTarget
            val ownerPc = owner
            val attempt: () -> Socket? = {
                val peer = runCatching { port().directPeer(ownerPc) }.getOrNull()
                directEndpoint(target, peer)?.let { endpoint ->
                    source.openDirectFlex(endpoint, ask)
                }
            }
            attempt
        } else {
            null
        }
        lateinit var started: MirrorFeed
        started = MirrorFeed(
            open = { source.openFlex(ask) },
            writer = PacketWriter(ParcelFileDescriptor.AutoCloseOutputStream(write), { on(SessionEvent.Broke(opening)) }),
            awake = ::keepOn,
            onOpened = { on(SessionEvent.Opened(opening)) },
            onEnd = { wasOpen -> handler.post { ended(started, opening, wasOpen) } },
            openDirect = openDirect,
            clipboard = { text -> clipboardFromPhone(started, opening, text) },
        )
        feed = started
        started.start()
        notices.flex(name(owner), waiting = false)
    }

    /** A clipboard change seen by the helper, passed on only to the owning PC with control. */
    private fun clipboardFromPhone(which: MirrorFeed, opening: Int, text: String) {
        handler.post {
            if (which !== feed || opening != gen) return@post
            val running = state as? SessionState.Running ?: return@post
            if (running.gen != opening) return@post
            val owner = running.pcId
            if (!clipboardForwardAllowed(true, true, pc, owner, mayControl(owner))) return@post
            sendClipboard(owner, text)
        }
    }

    /** The helper or its server ended the stream, or never began it. */
    private fun ended(which: MirrorFeed, opening: Int, wasOpen: Boolean) {
        if (which !== feed) return
        helper()?.lookAgain()
        val owner = (state as? SessionState.Running)?.takeIf { it.gen == opening }?.pcId ?: return
        on(if (wasOpen) SessionEvent.Ended(owner) else SessionEvent.OpenFailed(opening, false))
    }

    private fun keepOn(on: Boolean) {
        if (on) wifi.acquire() else if (wifi.isHeld) wifi.release()
    }

    /** Ends the stream, which ends the helper's server and what it changed on the phone. */
    private fun closeFeed() {
        route = null
        feed?.close()
        feed = null
        runCatching { readEnd?.close() }
        readEnd = null
        streamed = null
    }

    private fun run(effect: SessionEffect<FlexAsk>, pause: Boolean) {
        try {
            when (effect) {
                is SessionEffect.Answer -> {
                    Log.i(SCREEN_TAG, "flex answer ${effect.why.javaClass.simpleName}")
                    port().answerNot(effect.request, effect.why)
                }
                is SessionEffect.Stream -> {
                    val source = feed ?: return
                    val input = gate ?: return
                    if (source.isDirect) {
                        // Pictures travel over the PC's direct TLS connection (SPEC-52).
                        readEnd?.let { runCatching { it.close() } }
                        readEnd = null
                        streamed = effect.request
                        route = null
                        Log.i(SCREEN_TAG, "flex stream begins direct")
                        port().answerBytes(effect.request, ByteArray(0), DIRECT_CONTROL_MIME)
                        return
                    }
                    val end = readEnd?.detachFd() ?: return
                    readEnd = null
                    streamed = effect.request
                    // Before the answer: the PC's first input may follow it at once.
                    route = Route(effect.request, input, source)
                    Log.i(SCREEN_TAG, "flex stream begins")
                    port().answerFile(effect.request, end, null, CONTROL_MIME)
                }
                // Nobody is asked.
                is SessionEffect.Notify, SessionEffect.CancelAsk -> Unit
                is SessionEffect.Open -> open(effect.gen, effect.want)
                SessionEffect.Close -> {
                    closeFeed()
                    val owner = pc
                    if (pause && owner != null) {
                        notices.flex(name(owner), waiting = true)
                    } else {
                        pc = null
                        notices.cancelFlex()
                        if (wake.isHeld) wake.release()
                    }
                }
                is SessionEffect.Wait -> handler.postDelayed({ on(SessionEvent.WaitOver(effect.gen)) }, SESSION_WAIT_MS)
            }
        } catch (e: Exception) {
            Log.w(SCREEN_TAG, "flex effect failed ${e.javaClass.simpleName}")
        }
    }
}
