package dev.anyleap.companion.ui.photos

import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.anyleap.companion.R
import dev.anyleap.companion.data.Choice
import dev.anyleap.companion.data.allIsBlocked
import dev.anyleap.companion.data.mediaPermissionNames
import dev.anyleap.companion.data.modeOf
import dev.anyleap.companion.ui.InkCard
import dev.anyleap.companion.ui.LineIcon
import dev.anyleap.companion.ui.Muted
import dev.anyleap.companion.ui.theme.InkGold
import dev.anyleap.companion.ui.theme.rgb
import uniffi.anyleap_proto.MediaMode

/** What the user lets every paired PC see of the photos and videos. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PhotosScreen(model: PhotosModel, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val context = LocalContext.current
    val choice by model.choice.collectAsStateWithLifecycle()
    val picked by model.picked.collectAsStateWithLifecycle()
    val perms by model.perms.collectAsStateWithLifecycle()
    val failed by model.failed.collectAsStateWithLifecycle()
    var asked by remember { mutableStateOf(false) }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { model.refresh() }

    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        asked = true
        model.refresh()
    }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia()) { model.add(it) }
    fun requestAccess() = ask.launch(mediaPermissionNames(Build.VERSION.SDK_INT).toTypedArray())

    val mode = modeOf(choice, perms)
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Photos") },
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
            item {
                InkCard {
                    Option("Off", choice == Choice.Off) { model.select(Choice.Off) }
                    Option("All photos and videos", choice == Choice.All) {
                        asked = false
                        model.select(Choice.All)
                        // Asked for only here, when the user picks it.
                        if (!(perms.images && perms.videos)) requestAccess()
                    }
                    Option("Only ones I choose", choice == Choice.Chosen) { model.select(Choice.Chosen) }
                    Muted("Every paired PC can see what you allow here.")
                }
            }
            if (choice == Choice.Chosen) {
                item {
                    InkCard {
                        Text(
                            if (picked.isEmpty()) "No photos or videos yet" else "${picked.size} photos and videos",
                            style = MaterialTheme.typography.titleSmall,
                        )
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Button({ pick.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo)) }) {
                                Text("Add photos")
                            }
                            if (picked.isNotEmpty()) OutlinedButton(model::removeAll) { Text("Remove all") }
                        }
                        Muted("Removing them here does not delete them from the phone.")
                        if (failed > 0) {
                            Text(
                                "$failed could not be kept. Android holds only a limited number of picks.",
                                Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                                color = rgb(InkGold.WARNING),
                                style = MaterialTheme.typography.bodySmall,
                            )
                        }
                    }
                }
            }
            if (choice == Choice.All && mode == MediaMode.LIMITED) {
                item {
                    InkCard {
                        Text("Android limits this to selected photos", style = MaterialTheme.typography.titleSmall)
                        Muted("You allowed only some photos. PCs see just those, and Android can end this later.")
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Button(::requestAccess) { Text("Allow all") }
                            OutlinedButton({ model.select(Choice.Chosen) }) { Text("Choose here instead") }
                        }
                    }
                }
            }
            if (allIsBlocked(choice, perms)) {
                item {
                    InkCard(Modifier.semantics { liveRegion = LiveRegionMode.Polite }) {
                        Text("Android gave AnyLeap no access to your photos", style = MaterialTheme.typography.titleSmall)
                        Muted("Your PCs see nothing until you allow it, or choose photos here instead.")
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            // Once Android stops asking, only the settings page can allow it.
                            if (asked) {
                                Button({
                                    context.startActivity(
                                        Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null)),
                                    )
                                }) { Text("Open settings") }
                            } else {
                                Button(::requestAccess) { Text("Allow access") }
                            }
                            OutlinedButton({ model.select(Choice.Chosen) }) { Text("Choose here instead") }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun Option(label: String, selected: Boolean, onSelect: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).selectable(selected, role = Role.RadioButton, onClick = onSelect),
        Arrangement.spacedBy(8.dp),
        Alignment.CenterVertically,
    ) {
        RadioButton(selected, onClick = null)
        Text(label, style = MaterialTheme.typography.bodyLarge)
    }
}
