package dev.anyleap.companion.ui.share

import android.content.ClipboardManager
import android.graphics.Color
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.clickable
import androidx.compose.material3.Button
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.lifecycleScope
import dev.anyleap.companion.CompanionApp
import dev.anyleap.companion.data.ClipRead
import dev.anyleap.companion.data.Reach
import dev.anyleap.companion.data.ShareablePc
import dev.anyleap.companion.data.clipRead
import dev.anyleap.companion.data.soleReady
import dev.anyleap.companion.ui.InkCard
import dev.anyleap.companion.ui.Muted
import dev.anyleap.companion.ui.theme.AnyLeapTheme
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** The key Android puts on a clip the source marked sensitive (a password, say). */
private const val SENSITIVE = "android.content.extra.IS_SENSITIVE"

/**
 * The small sheet the Quick Settings tile opens. Not exported: only the tile, inside this app,
 * starts it. The clipboard is read once, when the window has focus (Android gives it to no one
 * else), and the text is never shown or logged.
 */
class ClipboardActivity : ComponentActivity() {
    private val app get() = application as CompanionApp
    private var read by mutableStateOf<ClipRead?>(null)
    private var done by mutableStateOf<String?>(null)
    private var sentTo by mutableStateOf<String?>(null)
    private var asked = false
    private var sent = false

    override fun onCreate(savedInstanceState: Bundle?) {
        val bars = SystemBarStyle.dark(Color.TRANSPARENT)
        enableEdgeToEdge(statusBarStyle = bars, navigationBarStyle = bars)
        super.onCreate(savedInstanceState)
        // Restored or reopened from history: the tap that asked for this is long gone, so never read or send.
        if (savedInstanceState != null || (intent.flags and android.content.Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0) {
            finish()
            return
        }
        setContent { AnyLeapTheme { Sheet() } }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (!hasFocus || asked || isFinishing) return
        asked = true
        val cm = getSystemService(ClipboardManager::class.java)
        val description = cm.primaryClipDescription
        val isText = description?.hasMimeType("text/*") == true
        // Only the plain text of the first item: never a uri's content or markup.
        val text = if (isText) cm.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text else null
        val sensitive = description?.extras?.getBoolean(SENSITIVE, false) == true
        read = clipRead(isText, text, sensitive)
    }

    @Composable
    private fun Sheet() {
        val pcs by remember { pcRows(app) }.collectAsStateWithLifecycle(emptyList())
        val clip = read
        val sole = soleReady(pcs)
        // One connected PC: a tap on the tile is the decision, so it goes at once.
        LaunchedEffect(clip, sole?.pcId) {
            if (clip is ClipRead.Text && sole != null) send(sole, clip)
        }
        Box(Modifier.fillMaxSize().clickable(onClick = ::finish), Alignment.BottomCenter) {
            InkCard(Modifier.navigationBarsPadding().padding(12.dp).clickable(enabled = false) {}) {
                Column(Modifier.padding(4.dp), Arrangement.spacedBy(10.dp)) {
                    Text("Clipboard to PC", style = MaterialTheme.typography.titleMedium)
                    when {
                        done != null -> Muted(done!!)
                        clip == null -> LinearProgressIndicator(Modifier.fillMaxWidth())
                        clip is ClipRead.Empty -> {
                            Text("Clipboard is empty", style = MaterialTheme.typography.titleSmall)
                            Muted("Copy some text first. Images and files go through Share.")
                        }
                        clip is ClipRead.TooLarge -> {
                            Text("That text is too long", style = MaterialTheme.typography.titleSmall)
                            Muted("Text over 1 MB cannot be sent.")
                        }
                        clip is ClipRead.Text && sole != null -> {
                            Text("Sending to ${sole.name}", style = MaterialTheme.typography.titleSmall)
                            LinearProgressIndicator(Modifier.fillMaxWidth())
                        }
                        clip is ClipRead.Text && pcs.count { it.reach == Reach.Ready } > 1 -> {
                            Muted("Choose a PC")
                            pcs.filter { it.reach == Reach.Ready }.forEach { pc ->
                                Button({ send(pc, clip) }, Modifier.fillMaxWidth()) { Text(pc.name) }
                            }
                        }
                        pcs.any { it.reach == Reach.TooOld } && pcs.none { it.reach == Reach.Ready } -> {
                            Text("Update AnyLeap on this PC", style = MaterialTheme.typography.titleSmall)
                            Muted("The PC is connected but too old to take a clipboard.")
                        }
                        else -> {
                            Text("No PC is connected", style = MaterialTheme.typography.titleSmall)
                            Muted("Connect a PC and tap the tile again.")
                        }
                    }
                    if (sentTo == null) OutlinedButton(::finish, Modifier.fillMaxWidth()) { Text("Close") }
                }
            }
        }
    }

    private fun send(pc: ShareablePc, clip: ClipRead.Text) {
        if (sent) return
        sent = true
        lifecycleScope.launch {
            val id = app.transfers.shareText(pc.pcId, pc.name, clip.text, clip.sensitive)
            sentTo = pc.name
            app.transfers.batches.collect { all ->
                val batch = all[id] ?: return@collect
                if (!batch.finished) return@collect
                done = if (batch.failed.isEmpty()) "Sent to ${pc.name}." else "It did not arrive on ${pc.name}."
                delay(if (batch.failed.isEmpty()) 1000 else 2500)
                app.transfers.forget(id)
                finish()
            }
        }
    }
}
