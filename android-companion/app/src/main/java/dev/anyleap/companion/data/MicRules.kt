package dev.anyleap.companion.data

import uniffi.anyleap_proto.TransferAnswer

/** How long the phone waits for its PC after a broken microphone stream. */
const val MIC_WAIT_MS = 60_000L

/**
 * The phone's microphone sent to a PC over the Companion (SPEC-51). No `android.*` imports:
 * `platform/MicControl.kt` carries out what the rules decide.
 */
sealed interface MicState {
    data object Idle : MicState

    /** A question (right off) or a one-tap notice (right on, Android refused the start) is up. */
    data class Asking(val pcId: String, val request: ULong, val token: Int, val rightOn: Boolean) : MicState

    /** The capture service is starting; [fromTap] marks a start caused by the user's tap. */
    data class Starting(val pcId: String, val gen: Int, val request: ULong, val fromTap: Boolean) : MicState

    data class Live(val pcId: String, val gen: Int) : MicState
    data class Waiting(val pcId: String, val gen: Int) : MicState
}

sealed interface MicEvent {
    data class Asked(
        val pcId: String,
        val request: ULong,
        val allowed: Boolean,
        val canAsk: Boolean,
        val retry: Boolean = false,
    ) : MicEvent

    data class Allowed(val pcId: String, val token: Int) : MicEvent
    data class Declined(val pcId: String, val token: Int) : MicEvent
    data class Gone(val request: ULong) : MicEvent
    data class Opened(val gen: Int) : MicEvent

    /** The service or the microphone could not start; [background] means Android refused it. */
    data class StartFailed(val gen: Int, val background: Boolean) : MicEvent

    data class Broke(val gen: Int) : MicEvent
    data class WaitOver(val gen: Int) : MicEvent
    data class PermissionRevoked(val pcId: String) : MicEvent
    data object Stop : MicEvent

    /** The PC ended it, was unpaired or removed; null: the link service ends. */
    data class Ended(val pcId: String?) : MicEvent
}

sealed interface MicEffect {
    data class Answer(val request: ULong, val why: TransferAnswer) : MicEffect
    data class Stream(val request: ULong) : MicEffect
    data class Ask(val pcId: String, val token: Int, val rightOn: Boolean) : MicEffect
    data object CancelAsk : MicEffect
    data class PersistAllowed(val pcId: String) : MicEffect
    data class Start(val pcId: String, val request: ULong, val gen: Int) : MicEffect
    data class Stop(val holdLocksForWait: Boolean = false) : MicEffect
    data class Wait(val gen: Int, val ms: Long = MIC_WAIT_MS) : MicEffect
}

/** Pure rules for the microphone session of one phone (SPEC-51). */
class MicSession(private val now: () -> Long) {
    var state: MicState = MicState.Idle
        private set

    private var gen = 0
    private var token = 0
    private var waitEnds = 0L

    /** PCs stopped from this phone: their retries are refused until a manual start or `PhoneMicEnd`. */
    private val refused = mutableSetOf<String>()

    fun on(event: MicEvent): List<MicEffect> = when (event) {
        is MicEvent.Asked -> asked(event)
        is MicEvent.Allowed -> allowed(event)
        is MicEvent.Declined -> declined(event)
        is MicEvent.Gone -> gone(event.request)
        is MicEvent.Opened -> opened(event.gen)
        is MicEvent.StartFailed -> startFailed(event)
        is MicEvent.Broke -> broke(event.gen)
        is MicEvent.WaitOver -> waitOver(event.gen)
        is MicEvent.PermissionRevoked -> revoked(event.pcId)
        MicEvent.Stop -> stop()
        is MicEvent.Ended -> ended(event.pcId)
    }

    private fun asked(e: MicEvent.Asked): List<MicEffect> {
        val busy = listOf(MicEffect.Answer(e.request, TransferAnswer.Busy))
        if (!e.retry) refused -= e.pcId
        else if (e.pcId in refused) return listOf(MicEffect.Answer(e.request, TransferAnswer.NotAllowed))

        // The timer stood still while the phone slept.
        (state as? MicState.Waiting)?.let { w ->
            if (now() >= waitEnds) {
                state = MicState.Idle
                return listOf(MicEffect.Stop()) + asked(e)
            }
        }

        fun begin(): List<MicEffect> {
            if (e.allowed) return open(e.pcId, e.request, fromTap = false)
            if (e.retry || !e.canAsk) {
                state = MicState.Idle
                return listOf(MicEffect.Answer(e.request, TransferAnswer.NotAllowed))
            }
            val t = ++token
            state = MicState.Asking(e.pcId, e.request, t, rightOn = false)
            return listOf(MicEffect.Ask(e.pcId, t, rightOn = false))
        }

        return when (val s = state) {
            MicState.Idle -> begin()
            is MicState.Asking -> if (s.pcId != e.pcId) busy else {
                val next = begin()
                val asks = next.any { it is MicEffect.Ask }
                val cancel: List<MicEffect> = if (asks) emptyList() else listOf(MicEffect.CancelAsk)
                listOf(MicEffect.Answer(s.request, TransferAnswer.Failed)) + cancel + next
            }
            is MicState.Starting -> if (s.pcId != e.pcId) busy else {
                listOf(MicEffect.Answer(s.request, TransferAnswer.Failed), MicEffect.Stop()) + begin()
            }
            is MicState.Live -> if (s.pcId != e.pcId) busy else listOf(MicEffect.Stop()) + begin()
            is MicState.Waiting -> when {
                s.pcId != e.pcId -> busy
                !e.allowed -> {
                    refused += e.pcId
                    state = MicState.Idle
                    listOf(MicEffect.Stop(), MicEffect.Answer(e.request, TransferAnswer.NotAllowed))
                }
                else -> begin()
            }
        }
    }

    private fun allowed(e: MicEvent.Allowed): List<MicEffect> {
        val s = state as? MicState.Asking ?: return emptyList()
        if (s.pcId != e.pcId || s.token != e.token) return emptyList()
        val persist: List<MicEffect> = if (s.rightOn) emptyList() else listOf(MicEffect.PersistAllowed(s.pcId))
        return listOf(MicEffect.CancelAsk) + persist + open(s.pcId, s.request, fromTap = true)
    }

    private fun declined(e: MicEvent.Declined): List<MicEffect> {
        val s = state as? MicState.Asking ?: return emptyList()
        if (s.pcId != e.pcId || s.token != e.token) return emptyList()
        state = MicState.Idle
        return listOf(MicEffect.CancelAsk, MicEffect.Answer(s.request, TransferAnswer.NotAllowed))
    }

    private fun gone(request: ULong): List<MicEffect> = when (val s = state) {
        is MicState.Asking -> if (s.request != request) emptyList() else {
            state = MicState.Idle
            listOf(MicEffect.CancelAsk)
        }
        is MicState.Starting -> if (s.request != request) emptyList() else {
            state = MicState.Idle
            listOf(MicEffect.Stop())
        }
        else -> emptyList()
    }

    private fun opened(g: Int): List<MicEffect> {
        val s = state as? MicState.Starting ?: return emptyList()
        if (s.gen != g) return emptyList()
        state = MicState.Live(s.pcId, s.gen)
        return listOf(MicEffect.Stream(s.request))
    }

    private fun startFailed(e: MicEvent.StartFailed): List<MicEffect> {
        val s = state as? MicState.Starting ?: return emptyList()
        if (s.gen != e.gen) return emptyList()
        return if (e.background && !s.fromTap) {
            // The right is on but Android refused a background start: one tap starts it.
            val t = ++token
            state = MicState.Asking(s.pcId, s.request, t, rightOn = true)
            listOf(MicEffect.Stop(), MicEffect.Ask(s.pcId, t, rightOn = true))
        } else {
            state = MicState.Idle
            listOf(MicEffect.Answer(s.request, TransferAnswer.Failed), MicEffect.Stop())
        }
    }

    private fun broke(g: Int): List<MicEffect> {
        val s = state as? MicState.Live ?: return emptyList()
        if (s.gen != g) return emptyList()
        state = MicState.Waiting(s.pcId, g)
        waitEnds = now() + MIC_WAIT_MS
        return listOf(MicEffect.Stop(holdLocksForWait = true), MicEffect.Wait(g))
    }

    private fun waitOver(g: Int): List<MicEffect> {
        if ((state as? MicState.Waiting)?.gen != g) return emptyList()
        if (now() < waitEnds) return emptyList()
        state = MicState.Idle
        return listOf(MicEffect.Stop())
    }

    private fun revoked(pcId: String): List<MicEffect> {
        refused += pcId
        return when (val s = state) {
            MicState.Idle -> emptyList()
            is MicState.Asking -> if (s.pcId != pcId) emptyList() else {
                state = MicState.Idle
                listOf(MicEffect.CancelAsk, MicEffect.Answer(s.request, TransferAnswer.NotAllowed))
            }
            is MicState.Starting -> if (s.pcId != pcId) emptyList() else {
                state = MicState.Idle
                listOf(MicEffect.Answer(s.request, TransferAnswer.NotAllowed), MicEffect.Stop())
            }
            is MicState.Live -> if (s.pcId != pcId) emptyList() else {
                state = MicState.Idle
                listOf(MicEffect.Stop())
            }
            is MicState.Waiting -> if (s.pcId != pcId) emptyList() else {
                state = MicState.Idle
                listOf(MicEffect.Stop())
            }
        }
    }

    private fun stop(): List<MicEffect> = when (val s = state) {
        MicState.Idle -> emptyList()
        is MicState.Asking -> emptyList()
        is MicState.Starting -> {
            refused += s.pcId
            state = MicState.Idle
            listOf(MicEffect.Answer(s.request, TransferAnswer.NotAllowed), MicEffect.Stop())
        }
        is MicState.Live -> {
            refused += s.pcId
            state = MicState.Idle
            listOf(MicEffect.Stop())
        }
        is MicState.Waiting -> {
            refused += s.pcId
            state = MicState.Idle
            listOf(MicEffect.Stop())
        }
    }

    private fun ended(pcId: String?): List<MicEffect> {
        if (pcId != null) refused -= pcId
        return when (val s = state) {
            MicState.Idle -> emptyList()
            is MicState.Asking -> if (pcId != null && pcId != s.pcId) emptyList() else {
                state = MicState.Idle
                listOf(MicEffect.CancelAsk, MicEffect.Answer(s.request, TransferAnswer.Failed))
            }
            is MicState.Starting -> if (pcId != null && pcId != s.pcId) emptyList() else {
                state = MicState.Idle
                listOf(MicEffect.Answer(s.request, TransferAnswer.Failed), MicEffect.Stop())
            }
            is MicState.Live -> if (pcId != null && pcId != s.pcId) emptyList() else {
                state = MicState.Idle
                listOf(MicEffect.Stop())
            }
            is MicState.Waiting -> if (pcId != null && pcId != s.pcId) emptyList() else {
                state = MicState.Idle
                listOf(MicEffect.Stop())
            }
        }
    }

    private fun open(pcId: String, request: ULong, fromTap: Boolean): List<MicEffect> {
        gen += 1
        state = MicState.Starting(pcId, gen, request, fromTap)
        return listOf(MicEffect.Start(pcId, request, gen))
    }
}
