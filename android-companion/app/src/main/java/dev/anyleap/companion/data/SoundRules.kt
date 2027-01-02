package dev.anyleap.companion.data

import uniffi.anyleap_proto.TransferAnswer

/** How long the phone waits for a PC after a broken PC-sound stream. */
const val SOUND_WAIT_MS = 60_000L

const val SOUND_SAMPLE_RATE = 48_000
const val SOUND_BYTES_PER_FRAME = 4 // stereo 16-bit
const val SOUND_TRACK_BUFFER_MS = 40
const val SOUND_TRACK_START_THRESHOLD_MS = 20

/**
 * AudioTrack buffer size: the device minimum, but only a short ring so the
 * shared `JitterBuffer` keeps its cushion instead of draining into the track.
 */
fun soundTrackBufferBytes(minBufBytes: Int): Int = maxOf(
    minBufBytes,
    SOUND_SAMPLE_RATE * SOUND_BYTES_PER_FRAME * SOUND_TRACK_BUFFER_MS / 1000,
)

/** Frames to buffer after `play()` before audio starts, capped to the buffer size. */
fun soundTrackStartThresholdFrames(bufferBytes: Int): Int {
    val bufferFrames = bufferBytes / SOUND_BYTES_PER_FRAME
    val wanted = SOUND_SAMPLE_RATE * SOUND_TRACK_START_THRESHOLD_MS / 1000
    return wanted.coerceAtMost(bufferFrames).coerceAtLeast(1)
}

enum class FocusState {
    GAIN,
    LOSS_TRANSIENT,
    LOSS,
}

sealed interface SoundState {
    data object Idle : SoundState
    data class Asking(val pcId: String, val request: ULong, val token: Int) : SoundState
    data class Playing(val pcId: String, val gen: Int, val pausedByCall: Boolean = false) : SoundState
    data class Waiting(val pcId: String, val gen: Int) : SoundState
}

sealed interface SoundEvent {
    data class Asked(
        val pcId: String,
        val request: ULong,
        val token: Int,
        val allowed: Boolean,
        val canAsk: Boolean,
        val retry: Boolean = false,
    ) : SoundEvent

    data class Allowed(val pcId: String, val token: Int) : SoundEvent
    data class Declined(val pcId: String, val token: Int) : SoundEvent
    data class Gone(val request: ULong) : SoundEvent
    data class Broke(val gen: Int) : SoundEvent
    data class WaitOver(val gen: Int) : SoundEvent
    data object Stop : SoundEvent
    data class PermissionRevoked(val pcId: String) : SoundEvent
    data class FocusChanged(val focus: FocusState) : SoundEvent
    data class DelayedFocus(val gen: Int) : SoundEvent
    data class AudioStartFailed(val gen: Int) : SoundEvent
    data class StreamEnded(val gen: Int) : SoundEvent
    /** PC ended normally (`PcSoundEnd` or EOF), unpaired, or link service stopped (`pcId == null`). */
    data class Ended(val pcId: String?) : SoundEvent
}

sealed interface SoundEffect {
    data class Answer(val request: ULong, val why: TransferAnswer) : SoundEffect
    data class NotifyAsk(val pcId: String, val token: Int) : SoundEffect
    data object CancelAsk : SoundEffect
    data class PersistAllowed(val pcId: String) : SoundEffect
    data class StartAudio(val pcId: String, val gen: Int, val request: ULong) : SoundEffect
    data class PauseAudio(val paused: Boolean) : SoundEffect
    data class StopAudio(val holdLocksForWait: Boolean = false) : SoundEffect
    data class Wait(val gen: Int, val ms: Long = SOUND_WAIT_MS) : SoundEffect
}

/**
 * Pure state machine for PC sound played on this phone (SPEC-48).
 * No `android.*` imports so every rule runs as a fast JVM unit test.
 */
class SoundSession(private val now: () -> Long) {
    var state: SoundState = SoundState.Idle
        private set

    private var gen = 0
    private var waitEnds = 0L

    /**
     * PCs stopped from this phone (Stop button, permission revoked, or permanent focus loss).
     * Automatic retries (`retry = true`) are refused until the user starts manually (`retry = false`).
     */
    private val refused = mutableSetOf<String>()

    fun on(event: SoundEvent): List<SoundEffect> = when (event) {
        is SoundEvent.Asked -> asked(event)
        is SoundEvent.Allowed -> {
            val s = asking(event.pcId, event.token)
            if (s == null) emptyList() else {
                listOf(
                    SoundEffect.CancelAsk,
                    SoundEffect.PersistAllowed(s.pcId),
                    startPlaying(s.pcId, s.request),
                )
            }
        }
        is SoundEvent.Declined -> {
            val s = asking(event.pcId, event.token)
            if (s == null) emptyList() else {
                state = SoundState.Idle
                listOf(SoundEffect.CancelAsk, SoundEffect.Answer(s.request, TransferAnswer.NotAllowed))
            }
        }
        is SoundEvent.Gone -> gone(event.request)
        is SoundEvent.Broke -> {
            val s = playing(event.gen)
            if (s == null) emptyList() else {
                state = SoundState.Waiting(s.pcId, s.gen)
                waitEnds = now() + SOUND_WAIT_MS
                listOf(SoundEffect.StopAudio(holdLocksForWait = true), SoundEffect.Wait(s.gen))
            }
        }
        is SoundEvent.WaitOver -> {
            if ((state as? SoundState.Waiting)?.gen != event.gen) emptyList() else {
                state = SoundState.Idle
                listOf(SoundEffect.StopAudio(holdLocksForWait = false))
            }
        }
        SoundEvent.Stop -> {
            ownerPc()?.let { if (state !is SoundState.Asking) refused += it }
            stopCurrent()
        }
        is SoundEvent.PermissionRevoked -> {
            refused += event.pcId
            if (ownerPc() == event.pcId) stopCurrent() else emptyList()
        }
        is SoundEvent.FocusChanged -> focusChanged(event.focus)
        is SoundEvent.DelayedFocus -> {
            val s = playing(event.gen)
            if (s == null || s.pausedByCall) emptyList() else {
                state = s.copy(pausedByCall = true)
                listOf(SoundEffect.PauseAudio(paused = true))
            }
        }
        is SoundEvent.AudioStartFailed -> {
            if ((state as? SoundState.Playing)?.gen != event.gen) emptyList() else {
                state = SoundState.Idle
                listOf(SoundEffect.StopAudio(holdLocksForWait = false))
            }
        }
        is SoundEvent.StreamEnded -> {
            if ((state as? SoundState.Playing)?.gen != event.gen) emptyList() else {
                state = SoundState.Idle
                listOf(SoundEffect.StopAudio(holdLocksForWait = false))
            }
        }
        is SoundEvent.Ended -> ended(event.pcId)
    }

    private fun asked(e: SoundEvent.Asked): List<SoundEffect> {
        val busy = listOf(SoundEffect.Answer(e.request, TransferAnswer.Busy))
        if (!e.retry) refused -= e.pcId
        else if (e.pcId in refused) return listOf(SoundEffect.Answer(e.request, TransferAnswer.NotAllowed))

        // Expire stale waiting session if device slept past the 60 s window.
        (state as? SoundState.Waiting)?.let { w ->
            if (now() >= waitEnds) {
                state = SoundState.Idle
                val prefix = listOf(SoundEffect.StopAudio(holdLocksForWait = false))
                return prefix + asked(e)
            } else if (w.pcId != e.pcId) {
                return busy
            }
        }

        fun askOrStart(): List<SoundEffect> {
            if (e.allowed) return listOf(startPlaying(e.pcId, e.request))
            if (e.retry || !e.canAsk) {
                state = SoundState.Idle
                return listOf(SoundEffect.Answer(e.request, TransferAnswer.NotAllowed))
            }
            state = SoundState.Asking(e.pcId, e.request, e.token)
            return listOf(SoundEffect.NotifyAsk(e.pcId, e.token))
        }

        return when (val s = state) {
            SoundState.Idle -> askOrStart()
            is SoundState.Asking -> if (s.pcId != e.pcId) busy else {
                listOf(SoundEffect.Answer(s.request, TransferAnswer.Failed)) + askOrStart().let {
                    if (e.allowed || e.canAsk) it else listOf(SoundEffect.CancelAsk) + it
                }
            }
            is SoundState.Playing -> if (s.pcId != e.pcId) busy else {
                if (!e.allowed) {
                    state = SoundState.Idle
                    refused += e.pcId
                    listOf(
                        SoundEffect.StopAudio(holdLocksForWait = false),
                        SoundEffect.Answer(e.request, TransferAnswer.NotAllowed),
                    )
                } else {
                    listOf(
                        SoundEffect.StopAudio(holdLocksForWait = false),
                        startPlaying(e.pcId, e.request),
                    )
                }
            }
            is SoundState.Waiting -> if (!e.allowed) {
                state = SoundState.Idle
                refused += e.pcId
                listOf(
                    SoundEffect.StopAudio(holdLocksForWait = false),
                    SoundEffect.Answer(e.request, TransferAnswer.NotAllowed),
                )
            } else {
                listOf(startPlaying(e.pcId, e.request))
            }
        }
    }

    private fun focusChanged(focus: FocusState): List<SoundEffect> {
        val s = state as? SoundState.Playing ?: return emptyList()
        return when (focus) {
            FocusState.LOSS_TRANSIENT -> {
                if (s.pausedByCall) emptyList() else {
                    state = s.copy(pausedByCall = true)
                    listOf(SoundEffect.PauseAudio(paused = true))
                }
            }
            FocusState.GAIN -> {
                if (!s.pausedByCall) emptyList() else {
                    state = s.copy(pausedByCall = false)
                    listOf(SoundEffect.PauseAudio(paused = false))
                }
            }
            FocusState.LOSS -> {
                refused += s.pcId
                state = SoundState.Idle
                listOf(SoundEffect.StopAudio(holdLocksForWait = false))
            }
        }
    }

    private fun startPlaying(pcId: String, request: ULong): SoundEffect {
        gen += 1
        state = SoundState.Playing(pcId, gen, pausedByCall = false)
        return SoundEffect.StartAudio(pcId, gen, request)
    }

    private fun asking(pcId: String, token: Int) =
        (state as? SoundState.Asking)?.takeIf { it.pcId == pcId && it.token == token }

    private fun playing(gen: Int) =
        (state as? SoundState.Playing)?.takeIf { it.gen == gen }

    private fun ownerPc(): String? = when (val s = state) {
        SoundState.Idle -> null
        is SoundState.Asking -> s.pcId
        is SoundState.Playing -> s.pcId
        is SoundState.Waiting -> s.pcId
    }

    private fun gone(request: ULong): List<SoundEffect> {
        val s = state as? SoundState.Asking ?: return emptyList()
        if (s.request != request) return emptyList()
        state = SoundState.Idle
        return listOf(SoundEffect.CancelAsk)
    }

    private fun stopCurrent(): List<SoundEffect> = when (state) {
        SoundState.Idle -> emptyList()
        is SoundState.Asking -> {
            val req = (state as SoundState.Asking).request
            state = SoundState.Idle
            listOf(SoundEffect.CancelAsk, SoundEffect.Answer(req, TransferAnswer.NotAllowed))
        }
        is SoundState.Playing, is SoundState.Waiting -> {
            state = SoundState.Idle
            listOf(SoundEffect.StopAudio(holdLocksForWait = false))
        }
    }

    private fun ended(pcId: String?): List<SoundEffect> {
        if (pcId != null) refused -= pcId
        val owner = ownerPc() ?: return emptyList()
        if (pcId != null && pcId != owner) return emptyList()
        return when (val s = state) {
            SoundState.Idle -> emptyList()
            is SoundState.Asking -> {
                state = SoundState.Idle
                listOf(SoundEffect.CancelAsk, SoundEffect.Answer(s.request, TransferAnswer.Failed))
            }
            is SoundState.Playing, is SoundState.Waiting -> {
                state = SoundState.Idle
                listOf(SoundEffect.StopAudio(holdLocksForWait = false))
            }
        }
    }
}
