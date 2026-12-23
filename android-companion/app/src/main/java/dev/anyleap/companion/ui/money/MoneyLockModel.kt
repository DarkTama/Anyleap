package dev.anyleap.companion.ui.money

import dev.anyleap.companion.ui.Screen
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow

enum class LockDecision { Open, Ask, OpenLockBroken }

/**
 * Money is shown, asked for, or shown with a notice. A lock that is on while the phone has no
 * screen lock any more cannot ask for anything: Money opens (nothing protects the phone either)
 * and says what to do, so nobody is locked out for good.
 */
fun lockDecision(enabled: Boolean, deviceSecure: Boolean, unlocked: Boolean): LockDecision = when {
    !enabled -> LockDecision.Open
    !deviceSecure -> LockDecision.OpenLockBroken
    unlocked -> LockDecision.Open
    else -> LockDecision.Ask
}

const val LOCK_BROKEN_TEXT =
    "This phone no longer has a screen lock, so Money cannot ask for it. " +
        "Set a screen lock again, or turn off the Money lock."

/**
 * Whether Money has been opened in this visit. Held in memory only, so a new process starts locked.
 * The activity says when it stops: not for a rotation, and not while the prompt itself is up (the
 * credential screen can push this app to the background).
 */
class LockSession {
    private val open = MutableStateFlow(false)

    /** For the screens: a copy kept in screen state would not see a prompt passed on another screen. */
    val unlockedFlow: StateFlow<Boolean> = open

    val unlocked: Boolean get() = open.value

    private var stoppedWhilePrompting = false

    @Volatile var prompting = false
        private set

    fun granted() {
        open.value = true
        prompting = false
        stoppedWhilePrompting = false
    }

    fun promptShown() {
        prompting = true
    }

    fun promptEnded() {
        prompting = false
        // The app went to the background while the prompt was up and the prompt then ended without a pass.
        if (stoppedWhilePrompting) open.value = false
        stoppedWhilePrompting = false
    }

    fun stopped(changingConfiguration: Boolean) {
        if (changingConfiguration) return
        if (prompting) {
            stoppedWhilePrompting = true
            return
        }
        open.value = false
    }
}

fun lockSwitchHint(deviceSecure: Boolean): String? =
    if (deviceSecure) null else "Set a screen lock on this phone to use this."

fun canTurnOn(deviceSecure: Boolean) = deviceSecure

/** Turning it off asks too, unless the phone has nothing to ask with. */
fun mustAskToTurnOff(deviceSecure: Boolean) = deviceSecure

/** The window hides from Recents and screenshots while a Money screen is up and the lock is on. */
fun wantsSecureWindow(lockOn: Boolean, screen: Screen): Boolean =
    lockOn && (screen == Screen.Money || screen == Screen.MoneySources)

enum class PromptStyle { DeviceCredentialFlag, Authenticators }

/** `setAllowedAuthenticators` exists from API 30; API 29 has only the device credential flag. */
fun promptStyle(sdk: Int) = if (sdk >= 30) PromptStyle.Authenticators else PromptStyle.DeviceCredentialFlag
