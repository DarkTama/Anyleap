package dev.anyleap.companion.ui.mic

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.net.Uri
import android.os.Bundle
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.lifecycleScope
import dev.anyleap.companion.CompanionApp
import dev.anyleap.companion.data.MicEvent
import dev.anyleap.companion.data.MicState
import dev.anyleap.companion.platform.EXTRA_PC
import dev.anyleap.companion.platform.EXTRA_TOKEN
import dev.anyleap.companion.platform.MicService
import dev.anyleap.companion.ui.InkCard
import dev.anyleap.companion.ui.Muted
import dev.anyleap.companion.ui.theme.AnyLeapTheme
import kotlinx.coroutines.launch

/**
 * Opened by **Allow** while `RECORD_AUDIO` is missing: asks for it, then lets the session start
 * while this screen is visible. Not exported. It starts nothing for a question no longer asked.
 */
class MicPermissionActivity : ComponentActivity() {
    private val mic get() = (application as CompanionApp).mic
    private var refused by mutableStateOf(false)
    private lateinit var pcId: String
    private var token = 0

    private val ask = registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        // Refused for good: only the system settings can change it.
        if (!granted) refused = !shouldShowRequestPermissionRationale(Manifest.permission.RECORD_AUDIO)
    }

    private fun asking() = mic.state.value.let { it is MicState.Asking && it.pcId == pcId && it.token == token }

    override fun onCreate(savedInstanceState: Bundle?) {
        val bars = SystemBarStyle.dark(Color.TRANSPARENT)
        enableEdgeToEdge(statusBarStyle = bars, navigationBarStyle = bars)
        super.onCreate(savedInstanceState)
        pcId = intent.getStringExtra(EXTRA_PC).orEmpty()
        token = intent.getIntExtra(EXTRA_TOKEN, 0)
        if (!asking()) return finish()
        // The PC gives up after 55 s: the screen goes with the question.
        lifecycleScope.launch { mic.state.collect { if (!asking()) finish() } }
        val name = mic.name(pcId)
        setContent {
            AnyLeapTheme {
                Box(Modifier.fillMaxSize().safeDrawingPadding().padding(16.dp), Alignment.BottomCenter) {
                    InkCard(Modifier.fillMaxWidth().verticalScroll(rememberScrollState())) {
                        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                            Text("Allow the microphone", style = MaterialTheme.typography.titleMedium)
                            Muted("$name asks to use this phone’s microphone. AnyLeap needs the microphone permission for that.")
                            Button(
                                onClick = { if (refused) settings() else ask.launch(Manifest.permission.RECORD_AUDIO) },
                                modifier = Modifier.fillMaxWidth(),
                            ) { Text(if (refused) "Open settings" else "Allow microphone") }
                            OutlinedButton(onClick = ::decline, modifier = Modifier.fillMaxWidth()) { Text("Decline") }
                        }
                    }
                }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        if (isFinishing || checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) return
        // Start the service while this screen is still in front, like the camera's permission screen.
        if (asking()) MicService.startAllow(this, pcId, token)
        finish()
    }

    private fun decline() {
        mic.on(MicEvent.Declined(pcId, token))
        finish()
    }

    private fun settings() = startActivity(
        Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", packageName, null)),
    )
}
