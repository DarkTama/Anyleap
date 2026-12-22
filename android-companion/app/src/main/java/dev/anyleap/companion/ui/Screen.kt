package dev.anyleap.companion.ui

enum class Screen { Onboarding, Home, Pair, Paired, Apps }

/**
 * With no PC there is nothing to show on Home, so pairing takes its place. This changes the screen
 * once instead of deriving it: storing a PC must not swap the pairing screen out mid-call.
 */
fun settle(screen: Screen, hasPcs: Boolean): Screen =
    if ((screen == Screen.Home || screen == Screen.Apps) && !hasPcs) Screen.Pair else screen
