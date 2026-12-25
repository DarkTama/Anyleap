package dev.anyleap.companion.ui.share

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.clickable
import androidx.compose.material3.Button
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import dev.anyleap.companion.R
import dev.anyleap.companion.data.Batch
import dev.anyleap.companion.data.ItemState
import dev.anyleap.companion.data.Reach
import dev.anyleap.companion.data.ShareablePc
import dev.anyleap.companion.data.failureText
import dev.anyleap.companion.ui.Chip
import dev.anyleap.companion.ui.InkCard
import dev.anyleap.companion.ui.LineIcon
import dev.anyleap.companion.ui.Muted
import dev.anyleap.companion.ui.theme.InkGold

/** What the share screen shows. Built by the activity; nothing here reads the link. */
sealed interface ShareUi {
    data class Message(val title: String, val detail: String) : ShareUi

    data object Preparing : ShareUi

    /** Before the send: [pcs] is every paired PC, [stage] says what happens next. */
    data class Choosing(
        val heading: String,
        val summary: String,
        val pcs: List<ShareablePc>,
        val stage: dev.anyleap.companion.data.ShareStage,
    ) : ShareUi

    data class Active(val batch: Batch, val canRetry: Boolean) : ShareUi
}

@Composable
fun ShareScreen(ui: ShareUi, onCancel: () -> Unit, onChoose: (ShareablePc) -> Unit, onRetry: () -> Unit, onDone: () -> Unit) {
    Scaffold { padding ->
        Column(
            Modifier.fillMaxSize().padding(padding).padding(horizontal = 16.dp, vertical = 12.dp),
            Arrangement.spacedBy(12.dp),
        ) {
            when (ui) {
                is ShareUi.Message -> {
                    Text(ui.title, style = MaterialTheme.typography.titleLarge)
                    Muted(ui.detail)
                    Button(onDone, Modifier.fillMaxWidth()) { Text("Close") }
                }
                ShareUi.Preparing -> {
                    Text("Getting ready", style = MaterialTheme.typography.titleLarge)
                    LinearProgressIndicator(Modifier.fillMaxWidth())
                    OutlinedButton(onCancel, Modifier.fillMaxWidth()) { Text("Cancel") }
                }
                is ShareUi.Choosing -> Choosing(ui, onCancel, onChoose)
                is ShareUi.Active -> Active(ui, onCancel, onRetry, onDone)
            }
        }
    }
}

@Composable
private fun ColumnScope.Choosing(ui: ShareUi.Choosing, onCancel: () -> Unit, onChoose: (ShareablePc) -> Unit) {
    val stage = ui.stage
    Text(ui.heading, style = MaterialTheme.typography.titleLarge)
    Muted(ui.summary)
    when (stage) {
        is dev.anyleap.companion.data.ShareStage.Waiting -> {
            Text("No PC is connected", style = MaterialTheme.typography.titleMedium)
            Muted("Keep this open. A PC shows up here as soon as it connects.")
        }
        is dev.anyleap.companion.data.ShareStage.Counting -> {
            Text("Sending to ${stage.pc.name}", style = MaterialTheme.typography.titleMedium)
            Muted("It starts in a moment. Cancel if this is not what you wanted.")
        }
        else -> {}
    }
    LazyColumn(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        items(ui.pcs, key = { it.pcId }) { pc ->
            val ready = pc.reach == Reach.Ready
            // Only a ready PC can be chosen, and only when there is a choice to make.
            val pick = ready && stage is dev.anyleap.companion.data.ShareStage.Choose
            InkCard(
                Modifier
                    .semantics { contentDescription = "${pc.name}, ${reachText(pc.reach)}" }
                    .let { if (pick) it.clickable { onChoose(pc) } else it },
            ) {
                Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
                    LineIcon(R.drawable.ic_pc)
                    Column(Modifier.weight(1f)) {
                        Text(pc.name, style = MaterialTheme.typography.titleSmall)
                        when (pc.reach) {
                            Reach.Ready -> Chip("Connected", InkGold.SUCCESS, InkGold.SUCCESS_BG)
                            Reach.TooOld -> Chip("Update AnyLeap on this PC", InkGold.WARNING, InkGold.WARNING_BG)
                            Reach.Offline -> Muted("Offline")
                        }
                    }
                }
            }
        }
    }
    OutlinedButton(onCancel, Modifier.fillMaxWidth()) { Text("Cancel") }
}

private fun reachText(r: Reach) = when (r) {
    Reach.Ready -> "connected"
    Reach.TooOld -> "connected, update AnyLeap on this PC"
    Reach.Offline -> "offline"
}

@Composable
private fun ColumnScope.Active(ui: ShareUi.Active, onCancel: () -> Unit, onRetry: () -> Unit, onDone: () -> Unit) {
    val b = ui.batch
    if (!b.finished) {
        Text("Sending to ${b.pcName}", style = MaterialTheme.typography.titleLarge)
        if (!b.isText) {
            val now = b.items.firstOrNull { it.state == ItemState.Running } ?: b.items.firstOrNull { it.state == ItemState.Queued }
            Muted("${(b.saved + 1).coerceAtMost(b.items.size)} of ${b.items.size}" + (now?.let { ", ${it.name}" } ?: ""))
            val total = b.totalBytes
            if (total != null && total > 0) LinearProgressIndicator({ (b.doneBytes.toFloat() / total).coerceIn(0f, 1f) }, Modifier.fillMaxWidth())
            else LinearProgressIndicator(Modifier.fillMaxWidth())
            Muted("Goes on when you leave this screen. Progress is in the notification.")
        } else {
            LinearProgressIndicator(Modifier.fillMaxWidth())
        }
        OutlinedButton(onCancel, Modifier.fillMaxWidth()) { Text("Cancel") }
        return
    }
    val failed = b.failed
    when {
        b.cancelled && failed.isEmpty() -> {
            Text("Cancelled", style = MaterialTheme.typography.titleLarge)
            if (b.saved > 0) Muted("${b.saved} ${if (b.saved == 1) "file was" else "files were"} saved on ${b.pcName} before that.")
        }
        failed.isEmpty() -> {
            Text("Sent to ${b.pcName}", style = MaterialTheme.typography.titleLarge)
            Muted(if (b.isText) "The text is on this PC's clipboard." else "${b.saved} ${if (b.saved == 1) "file is" else "files are"} saved on ${b.pcName}.")
        }
        else -> {
            Text(
                if (b.isText) "The text was not sent" else "${failed.size} ${if (failed.size == 1) "file was" else "files were"} not sent",
                style = MaterialTheme.typography.titleLarge,
            )
            LazyColumn(Modifier.weight(1f, fill = false), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                items(failed, key = { it.index }) { Muted((if (b.isText) "" else "${it.name}: ") + failureText(it.failure, b.pcName)) }
            }
            if (b.saved > 0) Muted("${b.saved} ${if (b.saved == 1) "file is" else "files are"} saved on ${b.pcName}.")
        }
    }
    if (failed.isNotEmpty() && ui.canRetry) Button(onRetry, Modifier.fillMaxWidth()) { Text("Try again") }
    OutlinedButton(onDone, Modifier.fillMaxWidth()) { Text("Close") }
}
