package dev.anyleap.companion.data

import uniffi.anyleap_proto.CameraWant
import uniffi.anyleap_proto.TransferAnswer
import kotlin.math.abs

/**
 * The one camera session of the phone (SPEC-42 §4.4). No `android.*` here: the rules are
 * [CameraSession], what they cause is done by `platform/CameraControl.kt`.
 */
sealed interface CameraState {
    data object Idle : CameraState
    data class Asking(val pcId: String, val request: ULong, val token: Int, val want: CameraWant) : CameraState
    /** The camera is open or opening; [pending] is the request that still waits for its stream. */
    data class Running(val pcId: String, val gen: Int, val pending: ULong?) : CameraState
    data class Waiting(val pcId: String, val gen: Int) : CameraState
}

sealed interface CameraEvent {
    data class Asked(val pcId: String, val request: ULong, val want: CameraWant, val token: Int, val canAsk: Boolean) : CameraEvent
    data class Tapped(val pcId: String, val token: Int) : CameraEvent
    data class Declined(val pcId: String, val token: Int) : CameraEvent
    data class Gone(val request: ULong) : CameraEvent
    data class Opened(val gen: Int) : CameraEvent
    data class OpenFailed(val gen: Int, val inUse: Boolean) : CameraEvent
    data class Lost(val gen: Int) : CameraEvent
    data class Broke(val gen: Int) : CameraEvent
    data class WaitOver(val gen: Int) : CameraEvent
    data object Stop : CameraEvent
    /** The PC stopped, was unpaired or removed this phone; null: the link service ends. */
    data class Ended(val pcId: String?) : CameraEvent
}

sealed interface CameraEffect {
    data class Answer(val request: ULong, val why: TransferAnswer) : CameraEffect
    data class Stream(val request: ULong) : CameraEffect
    data class Notify(val pcId: String, val token: Int) : CameraEffect
    data object CancelAsk : CameraEffect
    data class Open(val gen: Int, val want: CameraWant) : CameraEffect
    data object Close : CameraEffect
    data class Wait(val gen: Int) : CameraEffect
}

/** How long a session waits for its PC after a broken stream. */
const val CAMERA_WAIT_MS = 60_000L

/** [now] in milliseconds, of a clock that goes on while the phone sleeps. */
class CameraSession(private val now: () -> Long) {
    var state: CameraState = CameraState.Idle
        private set

    /** One per camera opened: what a replaced camera still reports carries an old one. */
    private var gen = 0
    private var waitEnds = 0L

    fun on(event: CameraEvent): List<CameraEffect> = when (event) {
        is CameraEvent.Asked -> asked(event)
        is CameraEvent.Tapped -> {
            val s = asking(event.pcId, event.token)
            if (s == null) emptyList() else listOf(CameraEffect.CancelAsk, open(s.pcId, s.request, s.want))
        }
        is CameraEvent.Declined -> {
            val s = asking(event.pcId, event.token)
            if (s == null) emptyList() else {
                state = CameraState.Idle
                listOf(CameraEffect.CancelAsk, CameraEffect.Answer(s.request, TransferAnswer.NotAllowed))
            }
        }
        is CameraEvent.Gone -> gone(event.request)
        is CameraEvent.Opened -> running(event.gen)?.let { s ->
            state = s.copy(pending = null)
            s.pending?.let { listOf(CameraEffect.Stream(it)) }
        }.orEmpty()
        is CameraEvent.OpenFailed -> running(event.gen)?.let { failed(it, event.inUse) }.orEmpty()
        is CameraEvent.Lost -> running(event.gen)?.let { failed(it, inUse = true) }.orEmpty()
        is CameraEvent.Broke -> running(event.gen)?.takeIf { it.pending == null }?.let { waitFor(it) }.orEmpty()
        is CameraEvent.WaitOver -> {
            if ((state as? CameraState.Waiting)?.gen != event.gen) emptyList() else {
                state = CameraState.Idle
                listOf(CameraEffect.Close)
            }
        }
        CameraEvent.Stop -> stop(TransferAnswer.NotAllowed)
        is CameraEvent.Ended -> ended(event.pcId)
    }

    private fun asked(e: CameraEvent.Asked): List<CameraEffect> {
        val busy = listOf(CameraEffect.Answer(e.request, TransferAnswer.Busy))
        fun ask(): List<CameraEffect> {
            if (!e.canAsk) {
                state = CameraState.Idle
                return listOf(CameraEffect.Answer(e.request, TransferAnswer.NotAllowed))
            }
            state = CameraState.Asking(e.pcId, e.request, e.token, e.want)
            return listOf(CameraEffect.Notify(e.pcId, e.token))
        }
        return when (val s = state) {
            CameraState.Idle -> ask()
            is CameraState.Asking -> if (s.pcId != e.pcId) busy else {
                listOf(CameraEffect.Answer(s.request, TransferAnswer.Failed)) + ask().let {
                    // A question that can no longer be shown is taken down.
                    if (e.canAsk) it else listOf(CameraEffect.CancelAsk) + it
                }
            }
            is CameraState.Running -> if (s.pcId != e.pcId) busy else {
                listOfNotNull(
                    s.pending?.let { CameraEffect.Answer(it, TransferAnswer.Failed) },
                    open(e.pcId, e.request, e.want),
                )
            }
            is CameraState.Waiting -> when {
                // The timer stands still while the phone sleeps.
                now() >= waitEnds -> on(CameraEvent.WaitOver(s.gen)) + ask()
                s.pcId != e.pcId -> busy
                else -> listOf(open(e.pcId, e.request, e.want))
            }
        }
    }

    private fun open(pcId: String, request: ULong, want: CameraWant): CameraEffect {
        gen += 1
        state = CameraState.Running(pcId, gen, request)
        return CameraEffect.Open(gen, want)
    }

    private fun asking(pcId: String, token: Int) =
        (state as? CameraState.Asking)?.takeIf { it.pcId == pcId && it.token == token }

    private fun running(gen: Int) = (state as? CameraState.Running)?.takeIf { it.gen == gen }

    private fun gone(request: ULong): List<CameraEffect> = when (val s = state) {
        is CameraState.Asking -> if (s.request != request) emptyList() else {
            state = CameraState.Idle
            listOf(CameraEffect.CancelAsk)
        }
        is CameraState.Running -> if (s.pending != request) emptyList() else waitFor(s)
        else -> emptyList()
    }

    /** The PC tries again by itself: the camera closes, the session stays. */
    private fun waitFor(s: CameraState.Running): List<CameraEffect> {
        state = CameraState.Waiting(s.pcId, s.gen)
        waitEnds = now() + CAMERA_WAIT_MS
        return listOf(CameraEffect.Close, CameraEffect.Wait(s.gen))
    }

    /** A request still open is refused; after the stream began, closing it is the clean end. */
    private fun failed(s: CameraState.Running, inUse: Boolean): List<CameraEffect> {
        state = CameraState.Idle
        val why = if (inUse) TransferAnswer.Busy else TransferAnswer.Failed
        return listOfNotNull(s.pending?.let { CameraEffect.Answer(it, why) }, CameraEffect.Close)
    }

    private fun stop(why: TransferAnswer): List<CameraEffect> {
        val s = state
        if (s !is CameraState.Running && s !is CameraState.Waiting) return emptyList()
        state = CameraState.Idle
        val pending = (s as? CameraState.Running)?.pending
        return listOfNotNull(pending?.let { CameraEffect.Answer(it, why) }, CameraEffect.Close)
    }

    private fun ended(pcId: String?): List<CameraEffect> {
        val s = state
        val owner = when (s) {
            CameraState.Idle -> return emptyList()
            is CameraState.Asking -> s.pcId
            is CameraState.Running -> s.pcId
            is CameraState.Waiting -> s.pcId
        }
        if (pcId != null && pcId != owner) return emptyList()
        if (s !is CameraState.Asking) return stop(TransferAnswer.Failed)
        state = CameraState.Idle
        return listOf(CameraEffect.CancelAsk, CameraEffect.Answer(s.request, TransferAnswer.Failed))
    }
}

data class Lens(val id: String, val facing: String, val sizes: List<Pair<Int, Int>>, val fps: List<IntRange>, val torch: Boolean)

/** By id; an unknown one falls back to the facing, and "" or a missing facing to the back one. */
fun chooseLens(lenses: List<Lens>, id: String?, facing: String): Lens? =
    lenses.find { it.id == id }
        ?: lenses.find { it.facing == facing }
        ?: lenses.find { it.facing == "back" }
        ?: lenses.firstOrNull()

/** The sizes within what a PC may ask for: 160x120 to 1920x1080, even sides. */
fun usableSizes(sizes: List<Pair<Int, Int>>): List<Pair<Int, Int>> =
    sizes.filter { (w, h) -> w in 160..1920 && h in 120..1080 && w % 2 == 0 && h % 2 == 0 }

fun chooseSize(sizes: List<Pair<Int, Int>>, width: Int, height: Int): Pair<Int, Int>? =
    sizes.minByOrNull { (w, h) -> abs(w - width) + abs(h - height) }

/** The highest rate of each range, as far as a PC may ask. */
fun rates(ranges: List<IntRange>): List<Int> = ranges.map { it.last }.filter { it in 1..60 }.distinct().sorted()

/** The range whose highest rate is nearest; of those the one that varies least. */
fun chooseFps(ranges: List<IntRange>, fps: Int): IntRange? {
    val top = rates(ranges).minWithOrNull(compareBy<Int> { abs(it - fps) }.thenByDescending { it }) ?: return null
    return ranges.filter { it.last == top }.maxByOrNull { it.first }
}
