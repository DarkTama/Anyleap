package dev.anyleap.companion.data

/**
 * What the screen session decides beside its [Session] (SPEC-43 §4.2). No `android.*` here: what
 * follows is done by `platform/ScreenControl.kt` and `platform/ScreenEncoder.kt`.
 */

/** A content narrower than this is stretched: encoders refuse thinner pictures. */
private const val MIN_SIDE = 128

/**
 * The picture size for a content of [width] x [height]: its longer side at most [maxSide], never
 * larger than the content, both sides on the encoder's [align]. An encoder that refuses a size is
 * offered a smaller one; null when it refuses all.
 */
fun captureSize(width: Int, height: Int, maxSide: Int, align: Int, supported: (Int, Int) -> Boolean): Pair<Int, Int>? {
    val longest = maxOf(width, height, 1)
    val step = maxOf(align, 2)
    return sequenceOf(maxSide, 1280, 960, 640).filter { it <= maxSide }.map { side ->
        val to = minOf(side, longest)
        fun side(px: Int) = maxOf((px.toLong() * to / longest).toInt(), MIN_SIDE) / step * step
        side(width) to side(height)
    }.firstOrNull { supported(it.first, it.second) }
}

enum class Nudge { NONE, KEY_FRAME, REDRAW }

/**
 * The look taken once a second while pictures are sent: [outputs] and [keys] are what the encoder
 * gave since the last one. Without it a picture dropped on a still screen would stay missing.
 */
fun nudge(screenOn: Boolean, outputs: Int, keys: Int): Nudge = when {
    !screenOn || keys > 0 -> Nudge.NONE
    outputs == 0 -> Nudge.REDRAW
    else -> Nudge.KEY_FRAME
}

/** Whether a `Close` among [effects] only pauses the share: the session then waits for its PC. */
fun pauses(effects: List<SessionEffect<*>>): Boolean = effects.any { it is SessionEffect.Wait }
