package dev.anyleap.companion.ui.onboarding

import android.os.Build
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleResumeEffect
import dev.anyleap.companion.R
import dev.anyleap.companion.platform.AccessGrants
import dev.anyleap.companion.ui.InkCard
import dev.anyleap.companion.ui.LineIcon
import dev.anyleap.companion.ui.Muted
import dev.anyleap.companion.ui.SuccessChip

private class RowCopy(val icon: Int, val title: String, val requirement: String, val why: String)

private fun copy(access: Access) = when (access) {
    Access.LocalNetwork -> RowCopy(
        R.drawable.ic_network, "Local network", "Required · Android 17+",
        "Finds your PCs and connects to them. Android may call this \"Nearby devices\".",
    )
    Access.Notifications -> RowCopy(
        R.drawable.ic_bell, "Show notifications", "Required · Android 13+",
        "Shows who you are connected to and warns about unknown devices.",
    )
    Access.NotificationAccess -> RowCopy(
        R.drawable.ic_message, "Notification access", "Required",
        "Sends your notifications to the PCs you choose and lets AnyLeap spot unknown debugging connections.",
    )
    Access.Background -> RowCopy(
        R.drawable.ic_battery, "Run in background", "Recommended",
        "Keeps the link to your PCs alive while the screen is off.",
    )
    Access.NearbyDevices -> RowCopy(
        R.drawable.ic_network, "Keep link awake", "Recommended · Android 12+",
        "Runs a low-power Bluetooth keep-alive so strict battery savers do not freeze the link while the screen is off.",
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun OnboardingScreen(onContinue: () -> Unit) {
    val context = LocalContext.current
    val activity = LocalActivity.current
    var granted by remember { mutableStateOf(AccessGrants.current(context)) }
    // Grants change in system dialogs and settings pages, so read them again on every return.
    LifecycleResumeEffect(Unit) {
        granted = AccessGrants.current(context)
        onPauseOrDispose {}
    }
    var asking by remember { mutableStateOf("") }
    val request = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { ok ->
        granted = AccessGrants.current(context)
        // Refused for good: the system shows no dialog any more, so App info is the only way.
        if (!ok && activity?.shouldShowRequestPermissionRationale(asking) == false) AccessGrants.openAppInfo(context)
    }
    val rows = onboardingRows(Build.VERSION.SDK_INT, granted)
    val left = requiredLeft(rows)

    Scaffold(
        topBar = { TopAppBar(title = { Text("AnyLeap") }) },
        bottomBar = {
            Column(Modifier.navigationBarsPadding().padding(horizontal = 16.dp, vertical = 8.dp)) {
                if (left > 0) {
                    Muted(
                        "$left required permission${if (left == 1) "" else "s"} left",
                        Modifier.align(Alignment.CenterHorizontally).padding(bottom = 6.dp),
                    )
                }
                Button(onContinue, Modifier.fillMaxWidth(), enabled = left == 0) { Text("Continue") }
            }
        },
    ) { padding ->
        LazyColumn(
            contentPadding = padding,
            verticalArrangement = Arrangement.spacedBy(10.dp),
            modifier = Modifier.padding(horizontal = 16.dp),
        ) {
            item {
                Text("Your phone on your own PCs, over your own network. No cloud.")
            }
            items(rows, key = { it.access }) { row ->
                val text = copy(row.access)
                InkCard {
                    Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
                        LineIcon(text.icon)
                        Column(Modifier.weight(1f)) {
                            Text(text.title, style = MaterialTheme.typography.titleSmall)
                            Muted(text.requirement)
                        }
                        if (row.granted) {
                            SuccessChip("Granted")
                        } else {
                            FilledTonalButton(
                                onClick = {
                                    val permission = AccessGrants.permission(row.access)
                                    if (permission != null) {
                                        asking = permission
                                        request.launch(permission)
                                    } else {
                                        AccessGrants.openSettings(context, row.access)
                                    }
                                },
                                modifier = Modifier.semantics { contentDescription = "Grant ${text.title}" },
                            ) { Text("Grant") }
                        }
                    }
                    Muted(text.why)
                }
            }
        }
    }
}
