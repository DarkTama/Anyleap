package dev.anyleap.companion.data

/** What a button of the page does; its label is its name on screen and for screen readers. */
enum class HelperAction(val label: String) {
    SetUp("Set up"),
    SetUpAgain("Set up again"),
    TryAgain("Try again"),
    DeveloperOptions("Open Developer options"),
    AllowNotifications("Allow notifications"),
    TurnOff("Turn off"),
    StartNow("Start now"),
    /** Only opens them; [DeveloperOptions] is a step of the set-up and begins one. */
    OpenSettings("Open Developer options"),
}

const val START_BY_ITSELF = "Start by itself"
const val START_BY_ITSELF_TEXT =
    "After a restart or a Wi-Fi change AnyLeap turns Wireless debugging on for a moment, only on Wi-Fi " +
        "where this worked before."

/**
 * The page **Control from a PC**: the state in words, its one next [action], and [other].
 * [startByItself] is the switch, null without one; [note] is a further line.
 */
data class HelperPage(
    val status: String,
    val action: HelperAction?,
    val other: HelperAction? = null,
    val startByItself: Boolean? = null,
    val note: String? = null,
)

/** [leftover]: a key, a record or the right of an earlier set-up is still here. */
fun helperPage(
    state: HelperState,
    leftover: Boolean,
    canNotify: Boolean,
    startByItself: Boolean? = null,
    usbDebugging: Boolean = true,
): HelperPage = stateOf(state, leftover, canNotify).copy(
    startByItself = startByItself.takeIf { leftover },
    note = "USB debugging is off, so Wireless debugging stays on while the helper runs."
        .takeIf { leftover && !usbDebugging },
)

private fun stateOf(state: HelperState, leftover: Boolean, canNotify: Boolean): HelperPage {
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
        HelperState.Stopped -> HelperPage(text, HelperAction.StartNow, HelperAction.TurnOff)
        HelperState.LeftOn -> HelperPage(text, HelperAction.OpenSettings, HelperAction.SetUp)
        is HelperState.Held -> HelperPage(
            text,
            when (state.why) {
                Hold.NotSetUp, Hold.SetUpAgain -> HelperAction.SetUpAgain
                Hold.SwitchedOff, Hold.UserTurnedOff, Hold.UnknownNetwork -> HelperAction.StartNow
                Hold.DeveloperOptionsOff, Hold.NoRight -> HelperAction.OpenSettings
                Hold.NoWifi -> null
            },
            // Turn off stays reachable: a held state has a record.
            HelperAction.TurnOff,
        )
        is HelperState.Working -> HelperPage(text, HelperAction.TurnOff.takeIf { state.step != Step.TurningOff })
        is HelperState.Failed -> if (state.returning) {
            HelperPage(text, HelperAction.StartNow, HelperAction.TurnOff)
        } else when (state.reason) {
            Reason.NotifyBlocked ->
                HelperPage(text, if (canNotify) HelperAction.SetUp else HelperAction.AllowNotifications, turnOff)
            Reason.NotTurnedOff, Reason.NotTurnedOffStillOn -> HelperPage(text, HelperAction.SetUpAgain, HelperAction.TurnOff)
            else -> HelperPage(text, HelperAction.TryAgain, HelperAction.TurnOff)
        }
    }
}
