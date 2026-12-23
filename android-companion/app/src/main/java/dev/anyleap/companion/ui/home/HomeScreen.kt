package dev.anyleap.companion.ui.home

import android.app.StatusBarManager
import android.content.ComponentName
import android.graphics.drawable.Icon
import android.os.Build
import android.text.format.DateUtils
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.anyleap.companion.R
import dev.anyleap.companion.data.modeOf
import dev.anyleap.companion.data.photosSummary
import dev.anyleap.companion.ui.photos.PhotosModel
import dev.anyleap.companion.data.DebugVerdict
import dev.anyleap.companion.data.ForwardingStore
import dev.anyleap.companion.data.Latency
import dev.anyleap.companion.data.PairedPc
import dev.anyleap.companion.data.PairedPcStore
import dev.anyleap.companion.data.debuggingName
import dev.anyleap.companion.data.debuggingOffHint
import dev.anyleap.companion.data.latencyBand
import dev.anyleap.companion.data.pendingRemovalText
import dev.anyleap.companion.platform.AccessGrants
import dev.anyleap.companion.platform.ClipboardTile
import dev.anyleap.companion.platform.DebugView
import dev.anyleap.companion.platform.Link
import dev.anyleap.companion.ui.Chip
import dev.anyleap.companion.ui.InkCard
import dev.anyleap.companion.ui.LineIcon
import dev.anyleap.companion.ui.Muted
import dev.anyleap.companion.ui.apps.forwardingSummary
import dev.anyleap.companion.ui.theme.InkGold
import dev.anyleap.companion.ui.theme.rgb
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import uniffi.anyleap_proto.AdbTransport
import uniffi.anyleap_proto.LinkState

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HomeScreen(
    store: PairedPcStore,
    removals: PairedPcStore,
    link: Link,
    debugState: StateFlow<DebugView>,
    forwardingStore: ForwardingStore,
    onOpenApps: () -> Unit,
    onOpenMoney: () -> Unit,
    onOpenPhotos: () -> Unit,
    photos: PhotosModel,
    onPairAnother: () -> Unit,
) {
    // The system's answer about photos may have changed while the app was away.
    androidx.lifecycle.compose.LifecycleEventEffect(androidx.lifecycle.Lifecycle.Event.ON_RESUME) { photos.refresh() }
    val photoChoice by photos.choice.collectAsStateWithLifecycle()
    val photoPicked by photos.picked.collectAsStateWithLifecycle()
    val photoPerms by photos.perms.collectAsStateWithLifecycle()
    val pcs by store.changes.collectAsStateWithLifecycle()
    val pending by removals.changes.collectAsStateWithLifecycle()
    val states by link.states.collectAsStateWithLifecycle()
    val signals by link.signals.collectAsStateWithLifecycle()
    val debug by debugState.collectAsStateWithLifecycle()
    val blocked by forwardingStore.blocked.collectAsStateWithLifecycle()
    // Hides this occurrence only: the next unknown connection shows again.
    var dismissed by rememberSaveable { mutableStateOf<Long?>(null) }
    val context = LocalContext.current
    var unpairing by remember { mutableStateOf<PairedPc?>(null) }
    val scope = rememberCoroutineScope()

    Scaffold(
        topBar = { TopAppBar(title = { Text("Your PCs") }) },
        bottomBar = {
            Button(onPairAnother, Modifier.fillMaxWidth().navigationBarsPadding().padding(horizontal = 16.dp, vertical = 8.dp)) {
                Text("Pair another PC")
            }
        },
    ) { padding ->
        LazyColumn(
            contentPadding = padding,
            verticalArrangement = Arrangement.spacedBy(10.dp),
            modifier = Modifier.padding(horizontal = 16.dp),
        ) {
            if (debug.verdict == DebugVerdict.Foreign && debug.occurrence != dismissed) {
                item(key = "foreign") {
                    ForeignBanner(
                        onDismiss = { dismissed = debug.occurrence },
                        onOpenSettings = { AccessGrants.openDeveloperOptions(context) },
                    )
                }
            }
            if (debug.verdict == DebugVerdict.Info) {
                item(key = "debugging") { Muted("Debugging is connected") }
            }
            items(pcs, key = { it.pcId }) { pc ->
                val presence = signals.presence[pc.pcId]
                PcCard(
                    pc,
                    online = states[pc.pcId] is LinkState.Online,
                    rttMs = signals.rttMs[pc.pcId],
                    presence = presence,
                    debuggingOff = debug.known && debuggingOffHint(pc, debug.wifiEnabled, presence),
                    onOpenSettings = { AccessGrants.openDeveloperOptions(context) },
                    onUnpair = { unpairing = pc },
                    onMayManage = { on -> scope.launch { link.setMayManage(pc.pcId, on) } },
                )
            }
            items(pending, key = { "removing-${it.pcId}" }) { pc ->
                InkCard { Muted(pendingRemovalText(pc.name)) }
            }
            item(key = "money") { MoneyRow(onOpenMoney) }
            // `requestAddTileService` exists from Android 13; before that the user adds the tile by hand.
            if (pcs.isNotEmpty() && Build.VERSION.SDK_INT >= 33) {
                item(key = "tile") { ClipboardTileCard() }
            }
            if (pcs.isNotEmpty()) {
                item(key = "photos") {
                    PhotosRow(photosSummary(photoChoice, modeOf(photoChoice, photoPerms), photoPicked.size), onOpenPhotos)
                }
            }
            if (pcs.isNotEmpty()) {
                item(key = "forwarding") { ForwardingCard(forwardingSummary(blocked), blocked == null, onOpenApps) }
            }
        }
    }

    unpairing?.let { pc ->
        AlertDialog(
            onDismissRequest = { unpairing = null },
            title = { Text("Unpair ${pc.name}?") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text("This phone stops sending new data to ${pc.name} immediately.")
                    Text("Data that PC already has stays there unless AnyLeap on that PC deletes it. AnyLeap will ask it to.")
                    Muted("If the PC is offline, AnyLeap keeps trying for 30 days. You can also remove this phone there.")
                }
            },
            dismissButton = { TextButton({ unpairing = null }) { Text("Cancel") } },
            confirmButton = {
                Button(
                    onClick = {
                        unpairing = null
                        scope.launch { link.unpair(pc.pcId) }
                    },
                    colors = ButtonDefaults.buttonColors(rgb(InkGold.DANGER_SOLID), rgb(InkGold.TEXT_STRONG)),
                ) { Text("Unpair") }
            },
        )
    }
}

@Composable
private fun PcCard(
    pc: PairedPc,
    online: Boolean,
    rttMs: Int?,
    presence: AdbTransport?,
    debuggingOff: Boolean,
    onOpenSettings: () -> Unit,
    onUnpair: () -> Unit,
    onMayManage: (Boolean) -> Unit,
) {
    var menu by remember { mutableStateOf(false) }
    InkCard {
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
            LineIcon(R.drawable.ic_pc)
            Column(Modifier.weight(1f)) {
                Text(pc.name, style = MaterialTheme.typography.titleSmall)
                if (online) {
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Chip("● Online", InkGold.SUCCESS, InkGold.SUCCESS_BG)
                        rttMs?.let { LatencyChip(it) }
                    }
                } else {
                    Muted("● Offline" + seen(pc))
                }
            }
            Box {
                IconButton({ menu = true }, Modifier.semantics { contentDescription = "More options for ${pc.name}" }) {
                    LineIcon(R.drawable.ic_more)
                }
                DropdownMenu(menu, onDismissRequest = { menu = false }) {
                    DropdownMenuItem(text = { Text("Unpair") }, onClick = { menu = false; onUnpair() })
                }
            }
        }
        // Usable while the PC is offline: it decides what the PC may do when it is back.
        Row(
            Modifier.fillMaxWidth().toggleable(pc.mayManage, role = Role.Switch, onValueChange = onMayManage)
                .semantics { contentDescription = "${pc.name} may manage settings" },
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f)) {
                Text("May manage settings", style = MaterialTheme.typography.titleSmall)
                Muted("Lets this PC change AnyLeap settings on this phone.")
            }
            Switch(pc.mayManage, onCheckedChange = null)
        }
        if (presence != null) {
            Text(
                "Also connected over ${presence.debuggingName} debugging",
                color = rgb(InkGold.MIST_300),
                style = MaterialTheme.typography.bodySmall,
            )
        }
        if (debuggingOff) {
            Surface(
                color = rgb(InkGold.WARNING_BG),
                contentColor = rgb(InkGold.WARNING),
                shape = RoundedCornerShape(12.dp),
                border = BorderStroke(1.dp, rgb(InkGold.WARNING)),
            ) {
                Row(
                    Modifier.fillMaxWidth().padding(horizontal = 10.dp, vertical = 8.dp),
                    Arrangement.spacedBy(8.dp),
                    Alignment.CenterVertically,
                ) {
                    LineIcon(R.drawable.ic_alert, Modifier.size(16.dp))
                    Text(
                        "Wireless debugging is off. ${pc.name} needs it for screen mirroring.",
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
            }
            TextButton(onOpenSettings) { Text("Open Developer options") }
        }
    }
}

@Composable
private fun PhotosRow(summary: String, onOpen: () -> Unit) {
    InkCard(Modifier.clip(RoundedCornerShape(16.dp)).clickable(role = Role.Button, onClick = onOpen)) {
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text("Photos for your PCs", style = MaterialTheme.typography.titleSmall)
                Muted(summary)
            }
            LineIcon(R.drawable.ic_back, Modifier.rotate(180f))
        }
    }
}

@Composable
private fun MoneyRow(onOpen: () -> Unit) {
    InkCard(Modifier.clip(RoundedCornerShape(16.dp)).clickable(role = Role.Button, onClick = onOpen)) {
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text("Money", style = MaterialTheme.typography.titleSmall)
                Muted("Spending and income from your bank and wallet apps")
            }
            LineIcon(R.drawable.ic_back, Modifier.rotate(180f))
        }
    }
}

@Composable
private fun ForwardingCard(summary: String, unreadable: Boolean, onOpen: () -> Unit) {
    InkCard(Modifier.clip(RoundedCornerShape(16.dp)).clickable(role = Role.Button, onClick = onOpen)) {
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text("Notifications sent to PCs", style = MaterialTheme.typography.titleSmall)
                Text(
                    summary,
                    color = if (unreadable) rgb(InkGold.WARNING) else MaterialTheme.colorScheme.onSurfaceVariant,
                    style = MaterialTheme.typography.bodySmall,
                )
            }
            // The back arrow turned round: it points into the list.
            LineIcon(R.drawable.ic_back, Modifier.rotate(180f))
        }
    }
}

@Composable
private fun LatencyChip(ms: Int) {
    val (word, ink, fill) = when (latencyBand(ms)) {
        Latency.Good -> Triple("Good", InkGold.SUCCESS, InkGold.SUCCESS_BG)
        Latency.Fair -> Triple("Fair", InkGold.WARNING, InkGold.WARNING_BG)
        Latency.Poor -> Triple("Poor", InkGold.DANGER, InkGold.DANGER_BG)
    }
    Chip("$ms ms · $word", ink, fill)
}

@Composable
private fun ForeignBanner(onDismiss: () -> Unit, onOpenSettings: () -> Unit) {
    Surface(
        color = rgb(InkGold.DANGER_BG),
        shape = RoundedCornerShape(16.dp),
        border = BorderStroke(1.dp, rgb(InkGold.DANGER)),
        modifier = Modifier.fillMaxWidth().semantics { liveRegion = LiveRegionMode.Assertive },
    ) {
        Column(Modifier.padding(horizontal = 14.dp, vertical = 12.dp), Arrangement.spacedBy(6.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                LineIcon(R.drawable.ic_alert)
                Text(
                    "Another device is connected over debugging — not one of your PCs",
                    Modifier.weight(1f),
                    rgb(InkGold.DANGER),
                    style = MaterialTheme.typography.titleSmall,
                )
                IconButton(onDismiss, Modifier.semantics { contentDescription = "Dismiss warning" }) {
                    LineIcon(R.drawable.ic_close)
                }
            }
            Text("If you don't recognise it, turn debugging off.", style = MaterialTheme.typography.bodySmall)
            OutlinedButton(onOpenSettings) { Text("Open Developer options") }
        }
    }
}

private fun seen(pc: PairedPc): String {
    val at = pc.lastSeenMs ?: return ""
    val ago = DateUtils.getRelativeTimeSpanString(at, System.currentTimeMillis(), DateUtils.MINUTE_IN_MILLIS)
    return " · seen " + ago.toString().replaceFirstChar { it.lowercase() }
}

/** Offers the Quick Settings tile that sends the clipboard to a PC. Gone once the tile is there. */
@androidx.annotation.RequiresApi(33)
@Composable
private fun ClipboardTileCard() {
    var added by rememberSaveable { mutableStateOf(false) }
    if (added) return
    val context = LocalContext.current
    InkCard {
        Text("Clipboard to PC", style = MaterialTheme.typography.titleSmall)
        Muted("Send what you copied to your PC from Quick Settings.")
        OutlinedButton({
            context.getSystemService(StatusBarManager::class.java).requestAddTileService(
                ComponentName(context, ClipboardTile::class.java),
                "Clipboard to PC",
                Icon.createWithResource(context, R.drawable.ic_clipboard),
                context.mainExecutor,
            ) { result ->
                if (result == StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_ADDED ||
                    result == StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_ALREADY_ADDED
                ) added = true
            }
        }) { Text("Add the tile") }
    }
}
