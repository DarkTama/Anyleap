package dev.anyleap.companion.ui.settings

import android.app.StatusBarManager
import android.content.ComponentName
import android.graphics.drawable.Icon
import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.anyleap.companion.BuildConfig
import dev.anyleap.companion.R
import dev.anyleap.companion.data.ForwardingStore
import dev.anyleap.companion.data.HISTORY_OPTIONS
import dev.anyleap.companion.data.HistoryStore
import dev.anyleap.companion.data.flexLine
import dev.anyleap.companion.data.historyLabel
import dev.anyleap.companion.data.modeOf
import dev.anyleap.companion.data.photosSummary
import dev.anyleap.companion.platform.ClipboardTile
import dev.anyleap.companion.platform.Link
import dev.anyleap.companion.platform.OverviewCollector
import dev.anyleap.companion.ui.InkCard
import dev.anyleap.companion.ui.Muted
import dev.anyleap.companion.ui.NavRow
import dev.anyleap.companion.ui.RadioRow
import dev.anyleap.companion.ui.apps.forwardingSummary
import dev.anyleap.companion.ui.photos.PhotosModel
import dev.anyleap.companion.ui.theme.InkGold
import dev.anyleap.companion.ui.theme.rgb
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** What holds for every PC. What each one receives is on its own page. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsScreen(
    link: Link,
    forwardingStore: ForwardingStore,
    history: HistoryStore,
    photos: PhotosModel,
    hasPcs: Boolean,
    onOpenApps: () -> Unit,
    onOpenPhotos: () -> Unit,
    onOpenSources: () -> Unit,
    onOpenHelper: () -> Unit,
    onOpenLicences: () -> Unit,
    onBack: () -> Unit,
) {
    BackHandler(onBack = onBack)
    val blocked by forwardingStore.blocked.collectAsStateWithLifecycle()
    val days by history.days.collectAsStateWithLifecycle()
    val choice by photos.choice.collectAsStateWithLifecycle()
    val picked by photos.picked.collectAsStateWithLifecycle()
    val perms by photos.perms.collectAsStateWithLifecycle()
    var picking by rememberSaveable { mutableStateOf(false) }
    // A shorter history waits here for the user's yes.
    var shorter by rememberSaveable { mutableStateOf<Int?>(null) }
    val scope = rememberCoroutineScope()

    Scaffold(topBar = { TopAppBar(title = { Text("Settings") }) }) { padding ->
        LazyColumn(
            Modifier.fillMaxSize().consumeWindowInsets(padding).padding(horizontal = 16.dp),
            contentPadding = padding,
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            item(key = "forwarding") {
                NavRow(
                    "Notifications sent to PCs",
                    forwardingSummary(blocked),
                    onOpenApps,
                    if (blocked == null) rgb(InkGold.WARNING) else MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            item(key = "history") {
                NavRow("Notification history on PCs", historyLabel(days), { picking = true })
            }
            item(key = "photos") {
                NavRow("Photos PCs may see", photosSummary(choice, modeOf(choice, perms), picked.size), onOpenPhotos)
            }
            item(key = "sources") {
                NavRow("Money sources", "The banking and wallet apps Money reads", onOpenSources)
            }
            item(key = "flex") { FlexCard() }
            if (BuildConfig.HELPER) {
                item(key = "helper") { NavRow("Control from a PC", "Set up a helper on this phone", onOpenHelper) }
            }
            // `requestAddTileService` exists from Android 13; before that the user adds the tile by hand.
            if (hasPcs && Build.VERSION.SDK_INT >= 33) {
                item(key = "tile") { ClipboardTileCard() }
            }
            if (BuildConfig.HELPER) {
                item(key = "licences") { NavRow("Licences", "Software the phone helper brings with it", onOpenLicences) }
            }
        }
    }

    if (picking) {
        AlertDialog(
            onDismissRequest = { picking = false },
            title = { Text("Notification history on PCs") },
            text = {
                Column(Modifier.verticalScroll(rememberScrollState())) {
                    HISTORY_OPTIONS.forEach { option ->
                        RadioRow(historyLabel(option), option == days) {
                            picking = false
                            if (history.shortens(option)) shorter = option
                            else scope.launch { link.setHistoryDays(option) }
                        }
                    }
                    Muted("One setting for all your PCs.")
                }
            },
            confirmButton = { TextButton({ picking = false }) { Text("Close") } },
        )
    }
    shorter?.let { next ->
        AlertDialog(
            onDismissRequest = { shorter = null },
            title = { Text("Keep $next days?") },
            text = { Text("PCs delete saved notifications older than $next days from this phone. This cannot be undone.") },
            dismissButton = { TextButton({ shorter = null }) { Text("Cancel") } },
            confirmButton = {
                TextButton({
                    shorter = null
                    scope.launch { link.setHistoryDays(next) }
                }) { Text("Shorten") }
            },
        )
    }
}

/** What this phone knows about Flex. Nothing to set. */
@Composable
private fun FlexCard() {
    val context = LocalContext.current
    // The note is a file: read off the main thread.
    val line by produceState<String?>(null) {
        value = withContext(Dispatchers.IO) { flexLine(OverviewCollector(context.applicationContext).flex()) }
    }
    InkCard {
        Text("Flex", style = MaterialTheme.typography.titleSmall)
        line?.let { Muted(it) }
    }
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
