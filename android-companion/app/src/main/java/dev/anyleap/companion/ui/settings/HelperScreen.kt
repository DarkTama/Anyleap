package dev.anyleap.companion.ui.settings

import android.Manifest
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.provider.Settings
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.anyleap.companion.R
import dev.anyleap.companion.data.HelperAction
import dev.anyleap.companion.data.HelperState
import dev.anyleap.companion.data.helperPage
import dev.anyleap.companion.platform.AccessGrants
import dev.anyleap.companion.platform.HelperControl
import dev.anyleap.companion.ui.InkCard
import dev.anyleap.companion.ui.LineIcon
import dev.anyleap.companion.ui.Muted
import kotlin.concurrent.thread
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** **Control from a PC** (SPEC-45): what the helper is, its state, and the one next step. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HelperScreen(helper: HelperControl, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val context = LocalContext.current
    val activity = LocalActivity.current
    val state by helper.setup.state.collectAsStateWithLifecycle()
    var visits by remember { mutableIntStateOf(0) }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { visits++ }
    // The helper is asked whenever the page is shown: only its own answer makes the state Ready.
    LaunchedEffect(visits) {
        if (visits > 0) withContext(Dispatchers.IO) { helper.setup.check() }
    }
    // What an earlier set-up left, and whether the code notification can be shown. Both may block.
    val found by produceState<Pair<Boolean, Boolean>?>(null, state, visits) {
        value = withContext(Dispatchers.IO) { helper.setup.leftover() to helper.canNotify() }
    }

    // The calls block, and go on when the page is left.
    fun begin() {
        thread { helper.begin() }
    }
    val askNotifications = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { ok ->
        if (ok) {
            begin()
        } else if (activity?.shouldShowRequestPermissionRationale(Manifest.permission.POST_NOTIFICATIONS) == false) {
            // Refused for good: Android shows no dialog any more.
            openNotificationSettings(context)
        }
    }
    fun act(action: HelperAction) {
        when (action) {
            HelperAction.SetUp, HelperAction.SetUpAgain, HelperAction.TryAgain -> begin()
            HelperAction.DeveloperOptions -> {
                begin() // brings back a notification that was swiped away
                AccessGrants.openDeveloperOptions(context)
            }
            HelperAction.AllowNotifications ->
                if (Build.VERSION.SDK_INT >= 33 &&
                    context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
                ) {
                    askNotifications.launch(Manifest.permission.POST_NOTIFICATIONS)
                } else {
                    openNotificationSettings(context)
                }
            HelperAction.TurnOff -> {
                thread { helper.setup.turnOff() }
            }
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Control from a PC") },
                navigationIcon = {
                    IconButton(onBack, Modifier.semantics { contentDescription = "Back" }) { LineIcon(R.drawable.ic_back) }
                },
            )
        },
    ) { padding ->
        LazyColumn(
            Modifier.fillMaxSize().consumeWindowInsets(padding).padding(horizontal = 16.dp),
            contentPadding = padding,
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            item(key = "state") {
                val (leftover, canNotify) = found ?: (false to false)
                val page = helperPage(state, leftover, canNotify)
                InkCard {
                    Text(
                        page.status,
                        Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                        style = MaterialTheme.typography.bodyLarge,
                    )
                    // No button before it is known what is stored: it could be the wrong one.
                    if (found != null) {
                        page.action?.let { action ->
                            Button({ act(action) }, Modifier.fillMaxWidth()) { Text(action.label) }
                        }
                        page.other?.let { action ->
                            OutlinedButton({ act(action) }, Modifier.fillMaxWidth()) { Text(action.label) }
                        }
                    }
                }
            }
            item(key = "what") {
                Section("What it is") {
                    Muted(
                        "A small program on this phone with the rights of Android's shell user. With those rights a " +
                            "program can see the screen, hear the sound, enter input, change settings and permissions, " +
                            "and install apps.",
                    )
                    Muted(
                        "For now it only starts, answers AnyLeap on this phone and turns off. No PC can show or " +
                            "control this phone with it.",
                    )
                    Muted("AnyLeap also gets the right to change secure settings. The key it pairs with stays on this phone.")
                    Muted("Some banking apps refuse to run while debugging is on.")
                }
            }
            if (state != HelperState.Unsupported) {
                item(key = "steps") {
                    Section("How to set it up") {
                        Muted("1. Tap Set up. AnyLeap shows a notification for the code.")
                        Muted(
                            "2. Tap Open Developer options and turn on Wireless debugging. If there are no Developer " +
                                "options: under About phone, tap Build number seven times.",
                        )
                        Muted("3. In Wireless debugging, tap Pair device with pairing code. Keep that window open.")
                        Muted(
                            "4. Pull the notifications down, tap Type the code and enter the six digits. " +
                                "Do Not Disturb can hide the pop-up.",
                        )
                        Muted("Switching USB debugging on or off can stop the helper, and so can a battery saver.")
                    }
                }
                item(key = "off") {
                    Section("Turning off") {
                        Muted(
                            "Turn off ends the helper, takes back the right to change secure settings, deletes the " +
                                "key and puts Wireless debugging back as it was.",
                        )
                        Muted("The entry in Android's Paired devices stays until you tap Forget there.")
                    }
                }
            }
        }
    }
}

@Composable
private fun Section(title: String, content: @Composable () -> Unit) {
    InkCard {
        Text(title, Modifier.semantics { heading() }, style = MaterialTheme.typography.titleSmall)
        content()
    }
}

private fun openNotificationSettings(context: Context) {
    try {
        context.startActivity(
            Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName),
        )
    } catch (e: ActivityNotFoundException) {
        AccessGrants.openAppInfo(context)
    }
}
