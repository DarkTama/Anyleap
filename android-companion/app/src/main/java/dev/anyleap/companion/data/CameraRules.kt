package dev.anyleap.companion.data

import uniffi.anyleap_proto.TransferAnswer
import kotlin.math.abs

/**
 * One session in which a PC takes video from the phone (SPEC-42 §4.4, SPEC-43 §4.2): the camera
 * or the screen, each with its own [Session]. [W] is what the PC wished for. No `android.*` here:
 * what the rules cause is done by `platform/CameraControl.kt` and `platform/ScreenControl.kt`.
 */
sealed interface SessionState<out W> {
    data object Idle : SessionState<Nothing>
    data class Asking<W>(val pcId: String, val request: ULong, val token: Int, val want: W) : SessionState<W>
    /** The source is open or opening; [pending] is the request that still waits for its stream. */
    /** [until]: set while the request is a retry, to the end of the wait it came from. */
    data class Running(val pcId: String, val gen: Int, val pending: ULong?, val until: Long? = null) : SessionState<Nothing>
    data class Waiting(val pcId: String, val gen: Int) : SessionState<Nothing>
}

sealed interface SessionEvent<out W> {
    data class Asked<W>(val pcId: String, val request: ULong, val want: W, val token: Int, val canAsk: Boolean, val retry: Boolean = false, val allowed: Boolean = false) : SessionEvent<W>
    data class Tapped(val pcId: String, val token: Int) : SessionEvent<Nothing>
    data class Declined(val pcId: String, val token: Int) : SessionEvent<Nothing>
    data class Gone(val request: ULong) : SessionEvent<Nothing>
    data class Opened(val gen: Int) : SessionEvent<Nothing>
    data class OpenFailed(val gen: Int, val inUse: Boolean) : SessionEvent<Nothing>
    data class Lost(val gen: Int) : SessionEvent<Nothing>
    data class Broke(val gen: Int) : SessionEvent<Nothing>
    data class WaitOver(val gen: Int) : SessionEvent<Nothing>
    data object Stop : SessionEvent<Nothing>
    /** Android ended the screen share by itself: the lock, another app, the system's own stop. */
    data object SystemStopped : SessionEvent<Nothing>
    /** The PC stopped, was unpaired or removed this phone; null: the link service ends. */
    data class Ended(val pcId: String?) : SessionEvent<Nothing>
}

sealed interface SessionEffect<out W> {
    data class Answer(val request: ULong, val why: TransferAnswer) : SessionEffect<Nothing>
    data class Stream(val request: ULong) : SessionEffect<Nothing>
    data class Notify(val pcId: String, val token: Int) : SessionEffect<Nothing>
    data object CancelAsk : SessionEffect<Nothing>
    data class Open<W>(val gen: Int, val want: W) : SessionEffect<W>
    /** With [Wait] in the same list the session only pauses; alone it is over. */
    data object Close : SessionEffect<Nothing>
    data class Wait(val gen: Int, val ms: Long = SESSION_WAIT_MS) : SessionEffect<Nothing>
}

/** How long a session waits for its PC after a broken stream. */
const val SESSION_WAIT_MS = 60_000L

/** [now] in milliseconds, of a clock that goes on while the phone sleeps. */
class Session<W>(private val now: () -> Long) {
    var state: SessionState<W> = SessionState.Idle
        private set

    /** One per opening: what a replaced source still reports carries an old one. */
    private var gen = 0
    private var waitEnds = 0L

    /**
     * The PCs that were stopped here: what they ask again by themselves is refused, until
     * their user starts anew or they say the session ended.
     */
    private val refused = mutableSetOf<String>()

    /** The session began without a question: it goes on only while that is still allowed. */
    private var unasked = false

    fun refuses(pcId: String) = pcId in refused

    fun on(event: SessionEvent<W>): List<SessionEffect<W>> = when (event) {
        is SessionEvent.Asked -> asked(event)
        is SessionEvent.Tapped -> {
            val s = asking(event.pcId, event.token)
            if (s == null) emptyList() else {
                unasked = false
                listOf(SessionEffect.CancelAsk, open(s.pcId, s.request, s.want))
            }
        }
        is SessionEvent.Declined -> {
            val s = asking(event.pcId, event.token)
            if (s == null) emptyList() else {
                state = SessionState.Idle
                listOf(SessionEffect.CancelAsk, SessionEffect.Answer(s.request, TransferAnswer.NotAllowed))
            }
        }
        is SessionEvent.Gone -> gone(event.request)
        is SessionEvent.Opened -> running(event.gen)?.let { s ->
            state = s.copy(pending = null, until = null)
            s.pending?.let { listOf(SessionEffect.Stream(it)) }
        }.orEmpty()
        is SessionEvent.OpenFailed -> running(event.gen)?.let { if (event.inUse) taken(it) else failed(it, inUse = false) }.orEmpty()
        is SessionEvent.Lost -> running(event.gen)?.let { taken(it) }.orEmpty()
        is SessionEvent.Broke -> running(event.gen)?.takeIf { it.pending == null }?.let { waitFor(it) }.orEmpty()
        is SessionEvent.WaitOver -> {
            if ((state as? SessionState.Waiting)?.gen != event.gen) emptyList() else {
                state = SessionState.Idle
                listOf(SessionEffect.Close)
            }
        }
        // Android's own Stop chip is a Stop too, and nothing tells it from the lock.
        SessionEvent.Stop, SessionEvent.SystemStopped -> {
            // Its stream may be broken already, noticed here or not: it will ask again.
            (state as? SessionState.Running)?.let { refused += it.pcId }
            (state as? SessionState.Waiting)?.let { refused += it.pcId }
            stop(TransferAnswer.NotAllowed)
        }
        is SessionEvent.Ended -> ended(event.pcId)
    }

    private fun asked(e: SessionEvent.Asked<W>): List<SessionEffect<W>> {
        val busy = listOf(SessionEffect.Answer(e.request, TransferAnswer.Busy))
        if (!e.retry) refused -= e.pcId
        else if (e.pcId in refused) return listOf(SessionEffect.Answer(e.request, TransferAnswer.NotAllowed))
        // Switched off, and the PC asks before the Stop of the switch is here: it ends, not rides on.
        val live = (state as? SessionState.Running)?.pcId ?: (state as? SessionState.Waiting)?.pcId
        if (unasked && !e.allowed && live == e.pcId) {
            unasked = false
            if (e.retry) refused += e.pcId
            val ends = stop(TransferAnswer.NotAllowed)
            return ends + if (e.retry) listOf(SessionEffect.Answer(e.request, TransferAnswer.NotAllowed)) else asked(e)
        }
        if (e.allowed && live == e.pcId) unasked = true
        fun ask(): List<SessionEffect<W>> {
            unasked = e.allowed
            if (!e.canAsk) {
                state = SessionState.Idle
                return listOf(SessionEffect.Answer(e.request, TransferAnswer.NotAllowed))
            }
            // Allowed beforehand: nothing is asked, the notice of the session tells.
            if (e.allowed) return listOf(open(e.pcId, e.request, e.want))
            state = SessionState.Asking(e.pcId, e.request, e.token, e.want)
            return listOf(SessionEffect.Notify(e.pcId, e.token))
        }
        return when (val s = state) {
            SessionState.Idle -> ask()
            is SessionState.Asking<W> -> if (s.pcId != e.pcId) busy else {
                listOf(SessionEffect.Answer(s.request, TransferAnswer.Failed)) + ask().let {
                    // A question that can no longer be shown is taken down.
                    if (e.canAsk && !e.allowed) it else listOf(SessionEffect.CancelAsk) + it
                }
            }
            is SessionState.Running -> if (s.pcId != e.pcId) busy else {
                listOfNotNull(
                    s.pending?.let { SessionEffect.Answer(it, TransferAnswer.Failed) },
                    // Replacing a stream that began is a retry for it: a camera in use is waited for.
                    open(e.pcId, e.request, e.want, s.until ?: (now() + SESSION_WAIT_MS).takeIf { s.pending == null }),
                )
            }
            is SessionState.Waiting -> when {
                // The timer stands still while the phone sleeps.
                now() >= waitEnds -> on(SessionEvent.WaitOver(s.gen)) + ask()
                s.pcId != e.pcId -> busy
                else -> listOf(open(e.pcId, e.request, e.want, waitEnds))
            }
        }
    }

    private fun open(pcId: String, request: ULong, want: W, until: Long? = null): SessionEffect<W> {
        gen += 1
        state = SessionState.Running(pcId, gen, request, until)
        return SessionEffect.Open(gen, want)
    }

    private fun asking(pcId: String, token: Int) =
        (state as? SessionState.Asking<W>)?.takeIf { it.pcId == pcId && it.token == token }

    private fun running(gen: Int) = (state as? SessionState.Running)?.takeIf { it.gen == gen }

    private fun gone(request: ULong): List<SessionEffect<W>> = when (val s = state) {
        is SessionState.Asking<W> -> if (s.request != request) emptyList() else {
            state = SessionState.Idle
            listOf(SessionEffect.CancelAsk)
        }
        is SessionState.Running -> if (s.pending != request) emptyList() else waitFor(s)
        else -> emptyList()
    }

    /** The PC tries again by itself: the camera closes, the session stays. */
    private fun waitFor(s: SessionState.Running): List<SessionEffect<W>> {
        state = SessionState.Waiting(s.pcId, s.gen)
        waitEnds = now() + SESSION_WAIT_MS
        return listOf(SessionEffect.Close, SessionEffect.Wait(s.gen))
    }

    /**
     * The source was taken, or is in use. A stream that began, or a retry for one, is waited
     * for like a broken one: the PC asks again. A first request is refused as busy.
     */
    private fun taken(s: SessionState.Running): List<SessionEffect<W>> {
        if (s.pending != null && s.until == null) return failed(s, inUse = true)
        // A retry does not begin the wait anew.
        val left = s.until?.let { it - now() } ?: SESSION_WAIT_MS
        if (left <= 0) return failed(s, inUse = true)
        state = SessionState.Waiting(s.pcId, s.gen)
        waitEnds = now() + left
        return listOfNotNull(
            s.pending?.let { SessionEffect.Answer(it, TransferAnswer.Busy) },
            SessionEffect.Close,
            SessionEffect.Wait(s.gen, left),
        )
    }

    /** A request still open is refused; after the stream began, closing it is the clean end. */
    private fun failed(s: SessionState.Running, inUse: Boolean): List<SessionEffect<W>> {
        state = SessionState.Idle
        val why = if (inUse) TransferAnswer.Busy else TransferAnswer.Failed
        return listOfNotNull(s.pending?.let { SessionEffect.Answer(it, why) }, SessionEffect.Close)
    }

    private fun stop(why: TransferAnswer): List<SessionEffect<W>> {
        val s = state
        if (s !is SessionState.Running && s !is SessionState.Waiting) return emptyList()
        state = SessionState.Idle
        val pending = (s as? SessionState.Running)?.pending
        return listOfNotNull(pending?.let { SessionEffect.Answer(it, why) }, SessionEffect.Close)
    }

    private fun ended(pcId: String?): List<SessionEffect<W>> {
        val effects = close(pcId)
        // The PC stopped by itself, or is gone: nothing of it is left to refuse.
        if (pcId != null) refused -= pcId
        return effects
    }

    private fun close(pcId: String?): List<SessionEffect<W>> {
        val s = state
        val owner = when (s) {
            SessionState.Idle -> return emptyList()
            is SessionState.Asking<W> -> s.pcId
            is SessionState.Running -> s.pcId
            is SessionState.Waiting -> s.pcId
        }
        if (pcId != null && pcId != owner) return emptyList()
        if (s !is SessionState.Asking<W>) return stop(TransferAnswer.Failed)
        state = SessionState.Idle
        return listOf(SessionEffect.CancelAsk, SessionEffect.Answer(s.request, TransferAnswer.Failed))
    }
}

/**
 * One choice of the PC's camera list: the camera [cameraId] as it is, or at the zoom ratio
 * [zoom]. [id] is what the PC sends back.
 */
data class Lens(
    val id: String,
    val facing: String,
    val sizes: List<Pair<Int, Int>>,
    val fps: List<IntRange>,
    val torch: Boolean,
    val zoom: Float? = null,
    val cameraId: String = id,
    /** The sizes that reach 60 frames a second in a high-speed session alone, with its range. */
    val highSpeed: Map<Pair<Int, Int>, IntRange> = emptyMap(),
)

/** A camera of Android's list. [minZoom] is null below Android 11. */
data class ListedCamera(
    val id: String,
    val facing: String,
    val sizes: List<Pair<Int, Int>>,
    val fps: List<IntRange>,
    val torch: Boolean,
    val minZoom: Float? = null,
    val focal: Float? = null,
    val sensorWidth: Float? = null,
    /** What Android names for a high-speed session, size by size. */
    val highSpeed: Map<Pair<Int, Int>, List<IntRange>> = emptyMap(),
)

/** How wide a camera sees; null when it does not say. */
private fun ListedCamera.view(): Float? =
    if (focal != null && focal > 0f && sensorWidth != null) sensorWidth / focal else null

/**
 * Every listed camera, each followed by its ultrawide entry: a smallest zoom ratio below 1
 * (Android 11 and newer), and no listed camera of the same side that already sees clearly wider.
 */
fun expandLenses(cameras: List<ListedCamera>, sdkInt: Int): List<Lens> {
    val listed = cameras.map { it.id }.toSet()
    return cameras.flatMap { c ->
        val lens = Lens(c.id, c.facing, c.sizes, c.fps, c.torch, highSpeed = highSpeedSizes(c))
        val ratio = c.minZoom?.takeIf { sdkInt >= 30 && it > 0f && it < 1f }
        val own = c.view()
        val wider = own != null && cameras.any { o ->
            val view = o.view()
            o.facing == c.facing && view != null && view > own * 1.25f
        }
        val id = "${c.id}@$ratio"
        // A camera of the list keeps its id.
        if (ratio == null || wider || id in listed) listOf(lens)
        // No high speed together with a zoom ratio.
        else listOf(lens, lens.copy(id = id, zoom = ratio, highSpeed = emptyMap()))
    }
}

/**
 * Of [ListedCamera.sizes], those that a high-speed session records at 60; none when a normal
 * range reaches 60. A range that stays at 60 is preferred.
 */
private fun highSpeedSizes(c: ListedCamera): Map<Pair<Int, Int>, IntRange> {
    if (c.fps.any { it.last >= 60 }) return emptyMap()
    return c.sizes.mapNotNull { size ->
        c.highSpeed[size].orEmpty().filter { it.last == 60 }.maxByOrNull { it.first }?.let { size to it }
    }.toMap()
}

/** What the camera is opened with. */
data class Recording(val size: Pair<Int, Int>, val fps: IntRange?, val highSpeed: Boolean)

/** [sizes]: those of the lens that the encoder takes too. */
fun recording(lens: Lens, sizes: List<Pair<Int, Int>>, width: Int, height: Int, fps: Int): Recording? {
    val size = chooseSize(sizes, width, height) ?: return null
    val fast = lens.highSpeed[size]
    // High speed only when 60 is what comes nearest to the wish.
    return if (fast != null && chooseFps(lens.fps + listOf(fast), fps) == fast) {
        Recording(size, fast, highSpeed = true)
    } else {
        Recording(size, chooseFps(lens.fps, fps), highSpeed = false)
    }
}

/**
 * What to open after the camera refused [refused]: a high-speed session becomes a normal one
 * at 30, at the same size. Null: nothing is left to try.
 */
fun afterRefusal(refused: Recording, lens: Lens): Recording? =
    if (refused.highSpeed) Recording(refused.size, chooseFps(lens.fps, 30), highSpeed = false) else null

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

/** What an app can read of a lens that the list of cameras leaves out. */
data class UnlistedLens(val facing: String, val minZoom: Float?, val focal: List<Float>, val sensorWidth: Float?)

fun unlistedIds(listed: List<String>): List<String> = (0..9).map { it.toString() } - listed.toSet()

/** For the log. [lens] is null when the id cannot be read. */
fun unlistedLine(id: String, lens: UnlistedLens?): String = if (lens == null) {
    "unlisted lens id=$id readable=no"
} else {
    "unlisted lens id=$id readable=yes facing=${lens.facing} minZoom=${lens.minZoom ?: "-"} " +
        "focal=${lens.focal.joinToString("/").ifEmpty { "-" }} sensorWidth=${lens.sensorWidth ?: "-"}"
}
