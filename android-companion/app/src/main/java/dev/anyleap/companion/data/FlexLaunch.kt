package dev.anyleap.companion.data

/** Multi-window: in a new task a portrait-only app fills the Flex display with it. */
private const val WINDOWING_MODE_MULTI_WINDOW = 6

/** portrait, sensorPortrait, reversePortrait and userPortrait. */
fun isPortraitOnly(screenOrientation: Int): Boolean = screenOrientation in setOf(1, 7, 9, 12)

/**
 * Starts a portrait-only app in the filling windowing mode, and as before when
 * that is refused. [start] gets the windowing mode, or null for today's start.
 */
fun startFilling(portraitOnly: Boolean, start: (windowingMode: Int?) -> Unit) {
    if (portraitOnly) {
        try {
            start(WINDOWING_MODE_MULTI_WINDOW)
            return
        } catch (_: Exception) {
            // Refused: fall through to today's start.
        }
    }
    start(null)
}
