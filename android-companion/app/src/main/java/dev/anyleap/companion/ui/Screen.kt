package dev.anyleap.companion.ui

enum class Screen { Onboarding, Home, Pair, Paired, Pc, Apps, Photos, AnyFlex, Money, MoneySources, Settings, Helper, Licences }

/**
 * With no PC there is nothing to show on the PCs tab, so pairing takes its place. This changes the
 * screen once instead of deriving it: storing a PC must not swap the pairing screen out mid-call.
 * Money and Settings stand on their own: they stay when the last PC goes. A page about a PC that is
 * gone ([pcKnown] false) goes back to the list.
 */
fun settle(screen: Screen, hasPcs: Boolean, pcKnown: Boolean = true): Screen {
    val listed = if ((screen == Screen.Pc || screen == Screen.Paired) && !pcKnown) Screen.Home else screen
    return if (listed == Screen.Home && !hasPcs) Screen.Pair else listed
}
