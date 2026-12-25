package dev.anyleap.companion.ui.apps

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.anyleap.companion.R
import dev.anyleap.companion.data.ForwardingStore
import dev.anyleap.companion.platform.Forwarding
import dev.anyleap.companion.ui.InkCard
import dev.anyleap.companion.ui.LineIcon
import dev.anyleap.companion.ui.Muted
import dev.anyleap.companion.ui.theme.InkGold
import dev.anyleap.companion.ui.theme.rgb
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import uniffi.anyleap_proto.ForwardingAppWire

/** Which apps' notifications reach the PCs. One list for all of them. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ForwardedAppsScreen(store: ForwardingStore, forwarding: Forwarding, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val blocked by store.blocked.collectAsStateWithLifecycle()
    val apps by forwarding.apps.collectAsStateWithLifecycle()
    var query by rememberSaveable { mutableStateOf("") }
    val scope = rememberCoroutineScope()
    // One at a time, so two quick taps on the same app are stored in the order they were made.
    val writes = remember { Dispatchers.IO.limitedParallelism(1) }
    // The installed apps may have changed since the list was last made.
    LaunchedEffect(Unit) { forwarding.requestRefresh() }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Sent to PCs") },
                navigationIcon = {
                    IconButton(onBack, Modifier.semantics { contentDescription = "Back" }) { LineIcon(R.drawable.ic_back) }
                },
            )
        },
    ) { padding ->
        val shown = matching(apps, query)
        LazyColumn(
            modifier = Modifier.fillMaxSize().consumeWindowInsets(padding).imePadding().padding(horizontal = 16.dp),
            contentPadding = padding,
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            item(key = "intro") {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Muted("Apps you turn off stay on this phone. This applies to all your PCs.")
                    Muted("Money on your PCs only records apps that are sent.")
                }
            }
            if (blocked == null) {
                item(key = "unreadable") {
                    InkCard(Modifier.semantics { liveRegion = LiveRegionMode.Polite }) {
                        Text(UNREADABLE, color = rgb(InkGold.WARNING), style = MaterialTheme.typography.bodyMedium)
                        Button({ scope.launch(writes) { store.reset() } }) { Text("Send all apps again") }
                    }
                }
            } else {
                item(key = "search") {
                    OutlinedTextField(
                        query, { query = it },
                        Modifier.fillMaxWidth(),
                        singleLine = true,
                        label = { Text("Search apps") },
                    )
                }
                if (shown.isEmpty() && query.isNotBlank()) {
                    item(key = "none") { Muted("No app matches.") }
                }
                items(shown, key = { it.`package` }) { app ->
                    val forwarded = app.`package` !in blocked.orEmpty()
                    AppRow(app.label, forwarded) { on ->
                        scope.launch(writes) { store.set(app.`package`, on) }
                    }
                }
            }
        }
    }
}

@Composable
private fun AppRow(label: String, forwarded: Boolean, onChange: (Boolean) -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            // The whole row is the switch, and the app's name is what a screen reader says.
            .toggleable(forwarded, role = Role.Switch, onValueChange = onChange)
            .semantics { contentDescription = "Send $label to PCs" }
            .heightIn(min = 48.dp)
            .padding(vertical = 6.dp),
        Arrangement.spacedBy(12.dp),
        Alignment.CenterVertically,
    ) {
        Surface(color = rgb(InkGold.INK_800), shape = CircleShape, modifier = Modifier.size(32.dp)) {
            Box(contentAlignment = Alignment.Center) {
                Text(label.take(1).uppercase(), style = MaterialTheme.typography.labelLarge, color = rgb(InkGold.MIST_300))
            }
        }
        Text(label, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyLarge)
        Switch(forwarded, onCheckedChange = null)
    }
    HorizontalDivider(color = rgb(InkGold.INK_700))
}
