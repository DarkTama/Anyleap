package dev.anyleap.companion

import android.content.Intent
import android.graphics.Color
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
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
import dev.anyleap.companion.ui.onboarding.OnboardingScreen
import dev.anyleap.companion.ui.onboarding.onboardingRows
import dev.anyleap.companion.ui.onboarding.requiredLeft
import dev.anyleap.companion.ui.pair.PairScreen
import dev.anyleap.companion.ui.pair.PairedScreen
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
        LaunchedEffect(screen, hasHome) { screen = settle(screen, hasHome) }
        when (screen) {
            Screen.Onboarding -> OnboardingScreen(onContinue = {
                LinkService.start(app)
                screen = Screen.Home
            })
            Screen.Home -> HomeScreen(
                app.pcStore, app.unpairStore, app.link, app.debug, app.forwardingStore,
                onOpenApps = { screen = Screen.Apps },
                onPairAnother = { screen = Screen.Pair },
            )
            Screen.Apps -> ForwardedAppsScreen(app.forwardingStore, app.forwarding, onBack = { screen = Screen.Home })
            Screen.Pair -> {
                val back = if (!hasHome) null else ({ screen = Screen.Home })
                if (back != null) BackHandler(onBack = back)
                PairScreen(app.link, onBack = back, onPaired = {
                    pairedName = it.name
                    LinkService.start(app)
                    screen = Screen.Paired
                })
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
