package dev.anyleap.companion.ui.home

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.anyleap.companion.BuildConfig
import dev.anyleap.companion.CompanionApp
import dev.anyleap.companion.R
import dev.anyleap.companion.data.Choice
import dev.anyleap.companion.data.HelperState
import dev.anyleap.companion.data.PairedPc
import dev.anyleap.companion.data.choices
import dev.anyleap.companion.data.debuggingOffHint
import dev.anyleap.companion.platform.AccessGrants
import dev.anyleap.companion.platform.DebugView
import dev.anyleap.companion.platform.Link
import dev.anyleap.companion.platform.MoneyHub
import dev.anyleap.companion.ui.ControlSwitch
import dev.anyleap.companion.ui.HearSoundSwitch
import dev.anyleap.companion.ui.InkCard
import dev.anyleap.companion.ui.LineIcon
import dev.anyleap.companion.ui.ManageSwitch
import dev.anyleap.companion.ui.MicSwitch
import dev.anyleap.companion.ui.Muted
import dev.anyleap.companion.ui.PlaySoundSwitch
import dev.anyleap.companion.ui.SharingSwitches
import dev.anyleap.companion.ui.photos.PhotosModel
import dev.anyleap.companion.ui.theme.InkGold
import dev.anyleap.companion.ui.theme.rgb
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import uniffi.anyleap_proto.LinkState

/** One PC: how it is linked, what it is sent, what it may do, and unpairing it. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PcScreen(
    pc: PairedPc,
    link: Link,
    debugState: StateFlow<DebugView>,
    money: MoneyHub,
    photos: PhotosModel,
    onOpenPhotos: () -> Unit,
    onOpenSources: () -> Unit,
    onBack: () -> Unit,
) {
    BackHandler(onBack = onBack)
    val states by link.states.collectAsStateWithLifecycle()
    val signals by link.signals.collectAsStateWithLifecycle()
    val debug by debugState.collectAsStateWithLifecycle()
    val photoChoice by photos.choice.collectAsStateWithLifecycle()
    val config by money.config.collectAsStateWithLifecycle()
    var unpairing by rememberSaveable { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    // Opens the book if it is not open: until then nothing is said about the sources.
    LaunchedEffect(Unit) { money.retryOpen() }
    val noSources = config?.let { cfg -> cfg.apps.all { it.sources.isEmpty() } } == true
    val presence = signals.presence[pc.pcId]
    val helperState: HelperState? = if (BuildConfig.HELPER) {
        val helper by (context.applicationContext as CompanionApp).helper.setup.state.collectAsStateWithLifecycle()
        helper
    } else {
        null
    }
    val helperReady = helperState == HelperState.Ready

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("PC") },
                navigationIcon = {
                    IconButton(onBack, Modifier.semantics { contentDescription = "Back" }) { LineIcon(R.drawable.ic_back) }
                },
            )
        },
    ) { padding ->
        Column(
            Modifier.fillMaxSize().padding(padding).consumeWindowInsets(padding)
                .verticalScroll(rememberScrollState()).padding(horizontal = 16.dp),
            Arrangement.spacedBy(10.dp),
        ) {
            InkCard {
                PcStatus(
                    pc,
                    online = states[pc.pcId] is LinkState.Online,
                    rttMs = signals.rttMs[pc.pcId],
                    presence = presence,
                    debuggingOff = debug.known && debuggingOffHint(pc, debug.wifiEnabled, presence, helperReady = helperReady),
                    onOpenSettings = { AccessGrants.openDeveloperOptions(context) },
                )
            }
            Heading("Sent to this PC")
            // Usable while the PC is offline: it decides what the PC gets when it is back.
            InkCard {
                SharingSwitches(
                    pc.name,
                    pc.choices(),
                    onChange = { scope.launch { link.setSharing(pc.pcId, change = it) } },
                    belowMoney = {
                        if (noSources) Missing("No Money sources yet.", "Add a Money source", onOpenSources)
                    },
                    belowPhotos = {
                        if (photoChoice == Choice.Off) Missing("No photos are shared yet.", "Choose photos PCs may see", onOpenPhotos)
                    },
                )
            }
            Heading("Allowed")
            InkCard {
                ManageSwitch(pc.name, pc.mayManage) { on -> scope.launch { link.setMayManage(pc.pcId, on) } }
                PlaySoundSwitch(pc.name, pc.mayPlaySound) { on -> scope.launch { link.setMayPlaySound(pc.pcId, on) } }
                MicSwitch(pc.name, pc.mayUseMic) { on -> scope.launch { link.setMayUseMic(pc.pcId, on) } }
                if (BuildConfig.HELPER) {
                    ControlSwitch(pc.name, pc.mayControl) { on -> scope.launch { link.setMayControl(pc.pcId, on) } }
                    HearSoundSwitch(pc.name, pc.mayHearSound) { on -> scope.launch { link.setMayHearSound(pc.pcId, on) } }
                    if (pc.mayControl && !helperReady) {
                        Text(
                            "The phone helper is not running, so this PC cannot control the phone now.",
                            color = rgb(InkGold.WARNING),
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                }
            }
            OutlinedButton({ unpairing = true }, Modifier.fillMaxWidth().padding(bottom = 16.dp).heightIn(min = 48.dp)) {
                Text("Unpair", color = rgb(InkGold.DANGER))
            }
        }
    }

    if (unpairing) {
        AlertDialog(
            onDismissRequest = { unpairing = false },
            title = { Text("Unpair ${pc.name}?") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text("This phone stops sending new data to ${pc.name} immediately.")
                    Text("Data that PC already has stays there unless AnyLeap on that PC deletes it. AnyLeap will ask it to.")
                    Muted("If the PC is offline, AnyLeap keeps trying for 30 days. You can also remove this phone there.")
                }
            },
            dismissButton = { TextButton({ unpairing = false }) { Text("Cancel") } },
            confirmButton = {
                Button(
                    onClick = {
                        unpairing = false
                        scope.launch { link.unpair(pc.pcId) }
                    },
                    colors = ButtonDefaults.buttonColors(rgb(InkGold.DANGER_SOLID), rgb(InkGold.TEXT_STRONG)),
                ) { Text("Unpair") }
            },
        )
    }
}

@Composable
private fun Heading(text: String) =
    Text(text, Modifier.semantics { heading() }, style = MaterialTheme.typography.titleMedium)

/** A switch is on for something there is none of yet: say so and lead there. */
@Composable
private fun Missing(text: String, action: String, onAction: () -> Unit) {
    Text(text, color = rgb(InkGold.WARNING), style = MaterialTheme.typography.bodySmall)
    TextButton(onAction, Modifier.heightIn(min = 48.dp)) { Text(action) }
}
