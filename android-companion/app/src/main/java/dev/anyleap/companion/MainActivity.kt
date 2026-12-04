package dev.anyleap.companion

import android.graphics.Color
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import dev.anyleap.companion.platform.AccessGrants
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
        setContent { AnyLeapTheme { App(application as CompanionApp) } }
    }

    private enum class Screen { Onboarding, Pair, Paired }

    @Composable
    private fun App(app: CompanionApp) {
        var screen by rememberSaveable {
            val ready = requiredLeft(onboardingRows(Build.VERSION.SDK_INT, AccessGrants.current(app))) == 0
            mutableStateOf(if (ready) Screen.Pair else Screen.Onboarding)
        }
        var pairedName by rememberSaveable { mutableStateOf("") }
        when (screen) {
            Screen.Onboarding -> OnboardingScreen(onContinue = { screen = Screen.Pair })
            Screen.Pair -> PairScreen(app.link, onBack = null, onPaired = { pairedName = it.name; screen = Screen.Paired })
            Screen.Paired -> {
                BackHandler { screen = Screen.Pair }
                PairedScreen(pairedName, onDone = { screen = Screen.Pair })
            }
        }
    }
}
