package dev.anyleap.companion

import android.content.Intent
import android.graphics.Color
import android.os.Build
import android.os.Bundle
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.compose.runtime.getValue
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.ui.unit.dp
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.anyleap.companion.platform.AccessGrants
import dev.anyleap.companion.platform.DndSystem
import dev.anyleap.companion.platform.LinkService
import dev.anyleap.companion.ui.Screen
import dev.anyleap.companion.ui.settle
import dev.anyleap.companion.ui.apps.ForwardedAppsScreen
import dev.anyleap.companion.ui.home.HomeScreen
import dev.anyleap.companion.ui.photos.PhotosModel
import dev.anyleap.companion.ui.photos.PhotosScreen
import dev.anyleap.companion.ui.onboarding.OnboardingScreen
import dev.anyleap.companion.ui.onboarding.onboardingRows
import dev.anyleap.companion.ui.onboarding.requiredLeft
import dev.anyleap.companion.ui.pair.PairScreen
import dev.anyleap.companion.ui.pair.PairedScreen
import dev.anyleap.companion.ui.money.LockDecision
import dev.anyleap.companion.ui.money.MoneyLock
import dev.anyleap.companion.ui.money.MoneyScreen
import dev.anyleap.companion.ui.money.MoneySourcesScreen
import dev.anyleap.companion.ui.money.lockDecision
import dev.anyleap.companion.ui.money.wantsSecureWindow
import dev.anyleap.companion.ui.theme.AnyLeapTheme

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        // The app is dark only: light bar icons whatever the system theme is.
        val bars = SystemBarStyle.dark(Color.TRANSPARENT)
        enableEdgeToEdge(statusBarStyle = bars, navigationBarStyle = bars)
        super.onCreate(savedInstanceState)
        // Only on a fresh start: a recreated activity still holds the intent it was first given.
        // Nor when reopened from Recents, which delivers the first intent again.
        if (savedInstanceState == null && intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY == 0) {
            openDndSettingsIfAsked(intent)
        }
        setContent { AnyLeapTheme { App(application as CompanionApp) } }
    }

    // The activity is already open when the notice is tapped.
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        openDndSettingsIfAsked(intent)
    }

    /** The extra does one thing: open the Do Not Disturb settings. Any app may send it, so it carries nothing else. */
    private fun openDndSettingsIfAsked(intent: Intent?) {
        // Another app's extras can fail to unpack.
        if (runCatching { intent?.getBooleanExtra(DndSystem.EXTRA_OPEN_SETTINGS, false) }.getOrNull() != true) return
        // Handled once.
        intent!!.removeExtra(DndSystem.EXTRA_OPEN_SETTINGS)
        AccessGrants.openDndSettings(this)
    }

    // Latency is sampled only while the app is visible.
    override fun onStart() {
        super.onStart()
        (application as CompanionApp).link.setRttReporting(true)
    }

    override fun onStop() {
        // A rotation is not a reason to ask again; leaving the app is.
        (application as CompanionApp).moneyLock.stopped(isChangingConfigurations)
        (application as CompanionApp).link.setRttReporting(false)
        super.onStop()
    }

    override fun onResume() {
        super.onResume()
        val app = application as CompanionApp
        // With the app open, restart the service if the system stopped it and retry at once.
        if (app.hasLinkWork) {
            LinkService.start(this)
            app.link.nudge()
        }
    }

    /**
     * Shows [content] when Money is open: always without the lock, and after the user passed it with the lock.
     * [content] gets whether the lock is on but the phone has no screen lock any more.
     */
    @Composable
    private fun MoneyGate(app: CompanionApp, lockOn: Boolean, onBack: () -> Unit, content: @Composable (Boolean) -> Unit) {
        // Watched, not copied: the Money sources screen can pass the prompt (turning the lock on) inside this gate.
        val unlocked by app.moneyLock.unlockedFlow.collectAsStateWithLifecycle()
        // Coming back from the background: the activity locked it when it stopped.
        var asks by remember { mutableStateOf(0) }
        LifecycleEventEffect(Lifecycle.Event.ON_START) {
            asks++
        }
        val secure = MoneyLock.deviceSecure(this)
        val decision = lockDecision(lockOn, secure, unlocked)
        if (decision == LockDecision.Ask) {
            BackHandler(onBack = onBack)
            fun ask() = MoneyLock.ask(this, app.moneyLock, "Open Money") { }
            // Once per visit, and again after the app was away: a cancelled prompt leaves the button.
            LaunchedEffect(asks) { ask() }
            androidx.compose.foundation.layout.Column(
                androidx.compose.ui.Modifier.fillMaxSize().safeDrawingPadding().padding(24.dp),
                androidx.compose.foundation.layout.Arrangement.spacedBy(12.dp, androidx.compose.ui.Alignment.CenterVertically),
                androidx.compose.ui.Alignment.CenterHorizontally,
            ) {
                Text("Money is locked", style = androidx.compose.material3.MaterialTheme.typography.titleMedium)
                Text("Open it with your fingerprint or screen lock.")
                androidx.compose.material3.Button(::ask) { Text("Unlock") }
                TextButton(onBack) { Text("Back") }
            }
        } else {
            content(decision == LockDecision.OpenLockBroken)
        }
    }

    @Composable
    private fun App(app: CompanionApp) {
        val pcs by app.pcStore.changes.collectAsStateWithLifecycle()
        val removals by app.unpairStore.changes.collectAsStateWithLifecycle()
        // A pending removal alone is still something Home has to show.
        val hasHome = pcs.isNotEmpty() || removals.isNotEmpty()
        val removedBy by app.link.removedBy.collectAsStateWithLifecycle()
        var screen by rememberSaveable {
            val ready = requiredLeft(onboardingRows(Build.VERSION.SDK_INT, AccessGrants.current(app))) == 0
            mutableStateOf(if (ready) Screen.Home else Screen.Onboarding)
        }
        var pairedName by rememberSaveable { mutableStateOf("") }
        val photosModel = remember { PhotosModel(app.mediaAccess, app.mediaServer) { app.link.transferable.value.isNotEmpty() } }
        LaunchedEffect(screen, hasHome) { screen = settle(screen, hasHome) }
        // The window is hidden from Recents and screenshots while a Money screen is up and the lock is on.
        val lockOn by app.moneyPrefs.lockOn.collectAsStateWithLifecycle()
        val secure = wantsSecureWindow(lockOn, screen)
        DisposableEffect(secure) {
            if (secure) window.setFlags(WindowManager.LayoutParams.FLAG_SECURE, WindowManager.LayoutParams.FLAG_SECURE)
            else window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
            onDispose { }
        }
        when (screen) {
            Screen.Onboarding -> OnboardingScreen(onContinue = {
                LinkService.start(app)
                screen = Screen.Home
            })
            Screen.Home -> HomeScreen(
                app.pcStore, app.unpairStore, app.link, app.debug, app.forwardingStore,
                onOpenApps = { screen = Screen.Apps },
                onOpenMoney = { screen = Screen.Money },
                onOpenPhotos = { screen = Screen.Photos },
                photos = photosModel,
                onPairAnother = { screen = Screen.Pair },
            )
            Screen.Photos -> PhotosScreen(photosModel, onBack = { screen = Screen.Home })
            Screen.Apps -> ForwardedAppsScreen(app.forwardingStore, app.forwarding, onBack = { screen = Screen.Home })
            Screen.Pair -> {
                val back = if (!hasHome) null else ({ screen = Screen.Home })
                if (back != null) BackHandler(onBack = back)
                PairScreen(app.link, onBack = back, onOpenMoney = { screen = Screen.Money }, onPaired = {
                    pairedName = it.name
                    LinkService.start(app)
                    screen = Screen.Paired
                })
            }
            Screen.Money, Screen.MoneySources -> MoneyGate(app, lockOn, onBack = { screen = Screen.Home }) { broken ->
                if (screen == Screen.Money) {
                    MoneyScreen(
                        app.money, app.moneyStore, app.moneyPrefs, pcs.size, broken,
                        onTurnOffLock = { app.moneyPrefs.setLock(false) },
                        onSources = { screen = Screen.MoneySources },
                        onBack = { screen = Screen.Home },
                    )
                } else {
                    MoneySourcesScreen(app.money, app.moneyPrefs, app.moneyLock, pcs.size, broken, onBack = { screen = Screen.Money })
                }
            }
            Screen.Paired -> {
                BackHandler { screen = Screen.Home }
                PairedScreen(pairedName, onDone = { screen = Screen.Home })
            }
        }
        removedBy.firstOrNull()?.let { name ->
            AlertDialog(
                onDismissRequest = app.link::acknowledgeRemoval,
                text = { Text("$name removed this phone") },
                confirmButton = { TextButton(app.link::acknowledgeRemoval) { Text("OK") } },
            )
        }
    }
}
