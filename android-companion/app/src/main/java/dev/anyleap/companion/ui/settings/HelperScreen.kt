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
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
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
import dev.anyleap.companion.data.START_BY_ITSELF
import dev.anyleap.companion.data.START_BY_ITSELF_TEXT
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
    // What an earlier set-up left, what the page depends on beside the state. All of it may block.
    var switched by remember { mutableIntStateOf(0) }
    val found by produceState<Found?>(null, state, visits, switched) {
        value = withContext(Dispatchers.IO) {
            Found(helper.setup.leftover(), helper.canNotify(), helper.setup.startSwitch(), helper.usbDebugging())
        }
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
            HelperAction.StartNow -> {
                thread { helper.startNow() }
            }
            HelperAction.OpenSettings -> AccessGrants.openDeveloperOptions(context)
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
                val seen = found ?: Found(leftover = false, canNotify = false, startByItself = null, usbDebugging = true)
                val page = helperPage(state, seen.leftover, seen.canNotify, seen.startByItself, seen.usbDebugging)
                InkCard {
                    Text(
                        page.status,
                        Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                        style = MaterialTheme.typography.bodyLarge,
                    )
                    page.note?.let { Muted(it) }
                    // No button before it is known what is stored: it could be the wrong one.
                    if (found != null) {
                        page.action?.let { action ->
                            Button({ act(action) }, Modifier.fillMaxWidth()) { Text(action.label) }
                        }
                        page.other?.let { action ->
                            OutlinedButton({ act(action) }, Modifier.fillMaxWidth()) { Text(action.label) }
                        }
                    }
                    page.startByItself?.let { on ->
                        StartSwitch(on) { wanted ->
                            val tap = helper.setup.tapped()
                            thread {
                                helper.setStartByItself(wanted, tap)
                                // Read again only once it is stored.
                                activity?.runOnUiThread { switched++ }
                            }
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
                        "A paired PC can see this screen after your tap on the phone. It can control this phone only " +
                            "if you turn on May control this phone on that PC's page.",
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
                        Muted(
                            "Without the helper, AnyLeap cannot switch Wireless debugging off; turn it off in " +
                                "Android settings, under Developer options.",
                        )
                        Muted("The entry in Android's Paired devices stays until you tap Forget there.")
                    }
                }
            }
        }
    }
}

private data class Found(
    val leftover: Boolean,
    val canNotify: Boolean,
    val startByItself: Boolean?,
    val usbDebugging: Boolean,
)

/** One target for a finger and a screen reader: the words and the switch. */
@Composable
private fun StartSwitch(on: Boolean, onChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().toggleable(value = on, role = Role.Switch, onValueChange = onChange),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(START_BY_ITSELF, style = MaterialTheme.typography.bodyLarge)
            Muted(START_BY_ITSELF_TEXT)
        }
        Switch(checked = on, onCheckedChange = null)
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
