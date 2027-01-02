package dev.anyleap.companion.ui.screen

import android.content.Intent
import android.media.projection.MediaProjectionManager
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.lifecycle.lifecycleScope
import dev.anyleap.companion.CompanionApp
import dev.anyleap.companion.data.SessionEvent
import dev.anyleap.companion.platform.EXTRA_PC
import dev.anyleap.companion.platform.EXTRA_TOKEN
import dev.anyleap.companion.platform.ScreenService
import kotlinx.coroutines.launch

private const val CONSENT = 1
private const val ASKED = "asked"

/**
 * Opened by **Show screen**: asks Android's own question, which names only AnyLeap, so it checks
 * the PC and the token before it asks and again with the answer. For a session through the phone
 * helper the tap is the whole answer and Android asks nothing. It draws nothing. Not exported.
 */
class ScreenConsentActivity : ComponentActivity() {
    private val screen get() = (application as CompanionApp).screen
    private lateinit var pcId: String
    private var token = 0
    private var asked = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        pcId = intent.getStringExtra(EXTRA_PC).orEmpty()
        token = intent.getIntExtra(EXTRA_TOKEN, 0)
        if (!screen.asking(pcId, token)) return finish()
        if (screen.askingHelper(pcId, token)) {
            screen.on(SessionEvent.Tapped(pcId, token))
            return finish()
        }
        // The question that is over takes Android's down with it.
        lifecycleScope.launch {
            screen.state.collect {
                if (!screen.asking(pcId, token)) {
                    @Suppress("DEPRECATION") finishActivity(CONSENT)
                    finish()
                }
            }
        }
        // Once: a recreated screen still has its question up.
        asked = savedInstanceState?.getBoolean(ASKED) == true
    }

    /**
     * Android's question is asked once this screen has the focus. Asked from `onCreate`, it came
     * up empty after a tap on a locked phone (seen on Android 16).
     */
    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (!hasFocus || asked || isFinishing || !screen.asking(pcId, token)) return
        asked = true
        @Suppress("DEPRECATION") // The request code is what lets the question be taken down.
        startActivityForResult(getSystemService(MediaProjectionManager::class.java).createScreenCaptureIntent(), CONSENT)
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putBoolean(ASKED, asked)
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        @Suppress("DEPRECATION") super.onActivityResult(requestCode, resultCode, data)
        if (requestCode != CONSENT) return
        if (screen.asking(pcId, token)) {
            if (resultCode == RESULT_OK && data != null) {
                ScreenService.start(this, pcId, token, resultCode, data)
            } else {
                screen.on(SessionEvent.Declined(pcId, token))
            }
        }
        finish()
    }
}
