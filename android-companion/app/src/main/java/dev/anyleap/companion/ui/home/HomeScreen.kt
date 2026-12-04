package dev.anyleap.companion.ui.home

import android.text.format.DateUtils
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.anyleap.companion.R
import dev.anyleap.companion.data.PairedPc
import dev.anyleap.companion.data.PairedPcStore
import dev.anyleap.companion.platform.Link
import dev.anyleap.companion.ui.InkCard
import dev.anyleap.companion.ui.LineIcon
import dev.anyleap.companion.ui.Muted
import dev.anyleap.companion.ui.theme.InkGold
import dev.anyleap.companion.ui.theme.rgb
import kotlinx.coroutines.launch
import uniffi.anyleap_proto.LinkState

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HomeScreen(store: PairedPcStore, link: Link, onPairAnother: () -> Unit) {
    val pcs by store.changes.collectAsStateWithLifecycle()
    val states by link.states.collectAsStateWithLifecycle()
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
            items(pcs, key = { it.pcId }) { pc ->
                PcCard(pc, online = states[pc.pcId] is LinkState.Online, onUnpair = { unpairing = pc })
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
                    Muted("If the PC is offline, the request may never reach it. Remove this phone there as well.")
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
private fun PcCard(pc: PairedPc, online: Boolean, onUnpair: () -> Unit) {
    var menu by remember { mutableStateOf(false) }
    InkCard {
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
            LineIcon(R.drawable.ic_pc)
            Column(Modifier.weight(1f)) {
                Text(pc.name, style = MaterialTheme.typography.titleSmall)
                if (online) {
                    Text("● Online", color = rgb(InkGold.SUCCESS), style = MaterialTheme.typography.bodySmall)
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
    }
}

private fun seen(pc: PairedPc): String {
    val at = pc.lastSeenMs ?: return ""
    val ago = DateUtils.getRelativeTimeSpanString(at, System.currentTimeMillis(), DateUtils.MINUTE_IN_MILLIS)
    return " · seen " + ago.toString().replaceFirstChar { it.lowercase() }
}
