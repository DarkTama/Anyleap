package dev.anyleap.companion.data

/** What a button of the page does; its label is its name on screen and for screen readers. */
enum class HelperAction(val label: String) {
    SetUp("Set up"),
    SetUpAgain("Set up again"),
    TryAgain("Try again"),
    DeveloperOptions("Open Developer options"),
    AllowNotifications("Allow notifications"),
    TurnOff("Turn off"),
}

/** The page **Control from a PC**: the state in words, its one next [action], and [other]. */
data class HelperPage(val status: String, val action: HelperAction?, val other: HelperAction? = null)

/** [leftover]: a key, a record or the right of an earlier set-up is still here. */
fun helperPage(state: HelperState, leftover: Boolean, canNotify: Boolean): HelperPage {
    val turnOff = HelperAction.TurnOff.takeIf { leftover }
    val text = helperText(state)
    return when (state) {
        HelperState.Unsupported -> HelperPage(text, null)
        HelperState.Off -> if (leftover) {
            HelperPage(
                "Not running. An earlier set-up left its key or the right to change secure settings. " +
                    "Set up again, or tap Turn off.",
                HelperAction.SetUpAgain,
                HelperAction.TurnOff,
            )
        } else {
            HelperPage(text, HelperAction.SetUp)
        }
        HelperState.WaitingForCode -> HelperPage(text, HelperAction.DeveloperOptions, HelperAction.TurnOff)
        HelperState.Ready -> HelperPage(text, HelperAction.TurnOff)
        HelperState.LeftOn -> HelperPage(text, HelperAction.SetUp)
        is HelperState.Held -> HelperPage(text, null, turnOff)
        is HelperState.Working -> HelperPage(text, HelperAction.TurnOff.takeIf { state.step != Step.TurningOff })
        is HelperState.Failed -> when (state.reason) {
            Reason.NotifyBlocked ->
                HelperPage(text, if (canNotify) HelperAction.SetUp else HelperAction.AllowNotifications, turnOff)
            Reason.NotTurnedOff -> HelperPage(text, HelperAction.SetUpAgain, HelperAction.TurnOff)
            else -> HelperPage(text, HelperAction.TryAgain, HelperAction.TurnOff)
        }
    }
}
