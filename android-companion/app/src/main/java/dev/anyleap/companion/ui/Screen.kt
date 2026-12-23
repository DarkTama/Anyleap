package dev.anyleap.companion.ui

enum class Screen { Onboarding, Home, Pair, Paired, Apps, Photos, Money, MoneySources }

/**
 * With no PC there is nothing to show on Home, so pairing takes its place. This changes the screen
 * once instead of deriving it: storing a PC must not swap the pairing screen out mid-call.
 * Money stands on its own: it captures without a PC, so its screens stay when the last PC goes.
 */
fun settle(screen: Screen, hasPcs: Boolean): Screen =
    if ((screen == Screen.Home || screen == Screen.Apps || screen == Screen.Photos) && !hasPcs) Screen.Pair else screen
