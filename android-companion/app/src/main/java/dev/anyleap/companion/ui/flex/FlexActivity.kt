package dev.anyleap.companion.ui.flex

import android.app.ActivityOptions
import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.res.Configuration
import android.graphics.Color
import android.os.Build
import android.os.Bundle
import android.view.Display
import android.view.KeyEvent
import android.view.WindowManager
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.lifecycleScope
import dev.anyleap.companion.CompanionApp
import dev.anyleap.companion.data.FlexApp
import dev.anyleap.companion.data.FlexInput
import dev.anyleap.companion.data.FlexKeyAction
import dev.anyleap.companion.data.FlexKeyCode
import dev.anyleap.companion.data.DIM_SAVE_ERROR
import dev.anyleap.companion.data.FlexState
import dev.anyleap.companion.data.PICK_ON_PHONE_MESSAGE
import dev.anyleap.companion.data.favouriteApps
import dev.anyleap.companion.data.isPortraitOnly
import dev.anyleap.companion.data.isSheetVisible
import dev.anyleap.companion.data.on
import dev.anyleap.companion.data.routeKey
import dev.anyleap.companion.data.sortApps
import dev.anyleap.companion.data.startFilling
import dev.anyleap.companion.data.wallpaperErrorText
import dev.anyleap.companion.platform.WallpaperImporter
import dev.anyleap.companion.platform.launcherEntries
import dev.anyleap.companion.ui.theme.AnyLeapTheme
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * AnyFlex: the launcher activity for a Flex virtual display (SPEC-46).
 * Started only by the shell (guarded by INJECT_EVENTS). Takes key events directly without a text
 * field so no soft keyboard opens on the phone's screen. One instance runs per virtual display;
 * all instances share [CompanionApp.favouriteStore].
 */
class FlexActivity : ComponentActivity() {
    private val app get() = application as CompanionApp

    private var state by mutableStateOf(FlexState())
    private var apps by mutableStateOf<List<FlexApp>>(emptyList())
    private var configVersion by mutableIntStateOf(0)
    private var launchError by mutableStateOf<String?>(null)
    private var wallpaperBusy by mutableStateOf(false)
    private var wallpaperError by mutableStateOf<String?>(null)
    private var wallpaperPanelOpen by mutableStateOf(false)
    private var homeColumns = 1
    private var sheetColumns = 1
    private lateinit var iconCache: FlexIconCache
    private val wallpaperImporter by lazy { WallpaperImporter(applicationContext, app.wallpaperStore, app.wallpaperCache) }

    private val pickWallpaper = registerForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri ->
        if (uri == null) return@registerForActivityResult
        wallpaperBusy = true
        wallpaperError = null
        lifecycleScope.launch {
            val result = wallpaperImporter.importFromUri(uri)
            wallpaperBusy = false
            wallpaperError = wallpaperErrorText(result)
        }
    }

    private var backCallback: OnBackInvokedCallback? = null
    private var packageReceiverRegistered = false

    private val packageReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context?, intent: Intent?) {
            iconCache.clear()
            reloadApps()
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        val bars = SystemBarStyle.dark(Color.TRANSPARENT)
        enableEdgeToEdge(statusBarStyle = bars, navigationBarStyle = bars)
        super.onCreate(savedInstanceState)

        if (finishOnDefaultDisplay()) return

        window.isNavigationBarContrastEnforced = false
        window.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_HIDDEN)
        iconCache = FlexIconCache(applicationContext)

        if (Build.VERSION.SDK_INT >= 33) {
            val cb = OnBackInvokedCallback { applyInput(FlexInput.Back) }
            onBackInvokedDispatcher.registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT, cb)
            backCallback = cb
        }

        reloadApps()

        setContent {
            AnyLeapTheme {
                val favourites by app.favouriteStore.favourites.collectAsStateWithLifecycle()
                val wallpaper by app.wallpaperStore.state.collectAsStateWithLifecycle()
                LaunchedEffect(launchError) {
                    if (launchError != null) {
                        delay(4_000L)
                        launchError = null
                    }
                }
                FlexScreen(
                    apps = apps,
                    favourites = favourites,
                    state = state,
                    iconCache = iconCache,
                    wallpaper = wallpaper,
                    wallpaperCache = app.wallpaperCache,
                    wallpaperBusy = wallpaperBusy,
                    wallpaperError = wallpaperError,
                    wallpaperPanelOpen = wallpaperPanelOpen,
                    configVersion = configVersion,
                    launchError = launchError,
                    onDismissError = { launchError = null },
                    onInput = ::applyInput,
                    onLaunch = ::launchApp,
                    onToggleFavourite = { component ->
                        lifecycleScope.launch(Dispatchers.IO) {
                            app.favouriteStore.toggle(component)
                        }
                    },
                    onWallpaperPanelOpenChange = { wallpaperPanelOpen = it },
                    onPickWallpaper = ::openWallpaperPicker,
                    onSetDim = { percent, onDone ->
                        lifecycleScope.launch {
                            val ok = withContext(Dispatchers.IO) { app.wallpaperStore.setDim(percent) }
                            if (ok) {
                                if (wallpaperError == DIM_SAVE_ERROR) wallpaperError = null
                            } else {
                                wallpaperError = DIM_SAVE_ERROR
                            }
                            onDone(ok)
                        }
                    },
                    onResetWallpaper = {
                        wallpaperError = null
                        wallpaperBusy = true
                        lifecycleScope.launch {
                            val ok = withContext(Dispatchers.IO) { app.wallpaperStore.reset() }
                            if (ok) app.wallpaperCache.clear()
                            wallpaperBusy = false
                            if (!ok) wallpaperError = "Could not remove the wallpaper."
                        }
                    },
                    onDismissWallpaperError = { wallpaperError = null },
                    onHomeColumnsChanged = { homeColumns = it },
                    onSheetColumnsChanged = { sheetColumns = it },
                )
            }
        }
    }

    override fun onStart() {
        super.onStart()
        if (!packageReceiverRegistered) {
            val filter = IntentFilter().apply {
                addAction(Intent.ACTION_PACKAGE_ADDED)
                addAction(Intent.ACTION_PACKAGE_REMOVED)
                addAction(Intent.ACTION_PACKAGE_REPLACED)
                addAction(Intent.ACTION_PACKAGE_CHANGED)
                addDataScheme("package")
            }
            ContextCompat.registerReceiver(this, packageReceiver, filter, ContextCompat.RECEIVER_NOT_EXPORTED)
            packageReceiverRegistered = true
        }
    }

    override fun onResume() {
        super.onResume()
        if (finishOnDefaultDisplay()) return
        configVersion++
        reloadApps()
        // In front on a second display: Flex works here. Off the main thread, so AnyFlex is not held up.
        lifecycleScope.launch(Dispatchers.IO) { app.flexNote.note(Build.FINGERPRINT) }
    }

    override fun onStop() {
        if (packageReceiverRegistered) {
            unregisterReceiver(packageReceiver)
            packageReceiverRegistered = false
        }
        super.onStop()
    }

    override fun onDestroy() {
        if (Build.VERSION.SDK_INT >= 33) {
            backCallback?.let { onBackInvokedDispatcher.unregisterOnBackInvokedCallback(it) }
            backCallback = null
        }
        super.onDestroy()
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        if (finishOnDefaultDisplay()) return
        configVersion++
    }

    @Deprecated("Deprecated in Java")
    @Suppress("OVERRIDE_DEPRECATION")
    override fun onBackPressed() {
        applyInput(FlexInput.Back)
    }

    /**
     * Routes typing, Backspace, Enter, Escape, and arrows directly so focus never swallows typing,
     * while Tab hands Enter and Space to the focused control until the next typing or arrow key.
     */
    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (wallpaperPanelOpen) {
            if (event.keyCode == KeyEvent.KEYCODE_ESCAPE || event.keyCode == KeyEvent.KEYCODE_BACK) {
                if (event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) {
                    wallpaperPanelOpen = false
                }
                return true
            }
            return super.dispatchKeyEvent(event)
        }
        @Suppress("DEPRECATION")
        val isMultiple = event.action == KeyEvent.ACTION_MULTIPLE
        val text = if (isMultiple) {
            @Suppress("DEPRECATION")
            event.characters.orEmpty()
        } else {
            val cp = event.getUnicodeChar(event.metaState)
            if (cp >= 32 && cp != 0x7F && !Character.isISOControl(cp)) String(Character.toChars(cp)) else ""
        }
        val key = when {
            isMultiple && text == " " -> FlexKeyCode.Space
            isMultiple -> FlexKeyCode.Other
            event.keyCode == KeyEvent.KEYCODE_TAB -> FlexKeyCode.Tab
            event.keyCode == KeyEvent.KEYCODE_ESCAPE -> FlexKeyCode.Escape
            event.keyCode == KeyEvent.KEYCODE_BACK -> FlexKeyCode.Back
            event.keyCode == KeyEvent.KEYCODE_DEL -> FlexKeyCode.Backspace
            event.keyCode == KeyEvent.KEYCODE_ENTER || event.keyCode == KeyEvent.KEYCODE_NUMPAD_ENTER -> FlexKeyCode.Enter
            event.keyCode == KeyEvent.KEYCODE_SPACE -> FlexKeyCode.Space
            event.keyCode == KeyEvent.KEYCODE_MENU -> FlexKeyCode.Menu
            event.keyCode == KeyEvent.KEYCODE_DPAD_LEFT -> FlexKeyCode.Left
            event.keyCode == KeyEvent.KEYCODE_DPAD_RIGHT -> FlexKeyCode.Right
            event.keyCode == KeyEvent.KEYCODE_DPAD_UP -> FlexKeyCode.Up
            event.keyCode == KeyEvent.KEYCODE_DPAD_DOWN -> FlexKeyCode.Down
            else -> FlexKeyCode.Other
        }
        val action = routeKey(
            key = key,
            text = text,
            tabFocus = state.tabFocus,
            ctrl = event.isCtrlPressed,
            alt = event.isAltPressed,
            meta = event.isMetaPressed,
        )
        return when (action) {
            FlexKeyAction.PassThrough -> super.dispatchKeyEvent(event)
            is FlexKeyAction.PassAndHandle -> {
                if (event.action == KeyEvent.ACTION_DOWN) {
                    applyInput(action.input)
                }
                super.dispatchKeyEvent(event)
            }
            is FlexKeyAction.Handle -> {
                val allowRepeat = action.input != FlexInput.Enter && action.input != FlexInput.Escape
                if ((event.action == KeyEvent.ACTION_DOWN || isMultiple) && (allowRepeat || event.repeatCount == 0)) {
                    applyInput(action.input)
                }
                true
            }
        }
    }

    private fun applyInput(input: FlexInput) {
        if (wallpaperPanelOpen && input == FlexInput.Back) {
            wallpaperPanelOpen = false
            return
        }
        val onHome = !isSheetVisible(state) && (input is FlexInput.Arrow || input is FlexInput.Enter)
        val targetApps = if (onHome) favouriteApps(apps, app.favouriteStore.favourites.value) else apps
        val cols = if (onHome) homeColumns else sheetColumns
        val result = state.on(input, targetApps, cols)
        if (result.open != null) {
            launchApp(result.open)
        } else {
            state = result.state
        }
    }

    private fun launchApp(component: String) {
        val parsed = ComponentName.unflattenFromString(component)
        if (parsed == null) {
            launchError = "Could not open that app."
            return
        }
        val intent = Intent(Intent.ACTION_MAIN)
            .addCategory(Intent.CATEGORY_LAUNCHER)
            .setComponent(parsed)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_RESET_TASK_IF_NEEDED)
        val options = ActivityOptions.makeBasic()
            .setLaunchDisplayId(currentDisplayId())
            .toBundle()
        val portraitOnly = runCatching {
            isPortraitOnly(packageManager.getActivityInfo(parsed, 0).screenOrientation)
        }.getOrDefault(false)
        try {
            startFilling(portraitOnly) { windowingMode ->
                val bundle = Bundle(options)
                if (windowingMode != null) bundle.putInt("android.activity.windowingMode", windowingMode)
                startActivity(intent, bundle)
            }
            launchError = null
            state = FlexState()
        } catch (_: Exception) {
            val label = apps.firstOrNull { it.component == component }?.label ?: "That app"
            launchError = "Could not open $label."
        }
    }

    private fun reloadApps() {
        lifecycleScope.launch {
            val loaded = withContext(Dispatchers.IO) {
                sortApps(
                    launcherEntries(applicationContext)
                        .distinctBy { it.component }
                        .map { FlexApp(it.component, it.label) },
                )
            }
            apps = loaded
        }
    }

    private fun openWallpaperPicker() {
        wallpaperError = null
        try {
            pickWallpaper.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
        } catch (_: Exception) {
            wallpaperError = PICK_ON_PHONE_MESSAGE
        }
    }

    /** AnyFlex never sits on the phone's own display, also not after the system moved it there. */
    private fun finishOnDefaultDisplay(): Boolean {
        if (currentDisplayId() != Display.DEFAULT_DISPLAY) return false
        finish()
        return true
    }

    @Suppress("DEPRECATION")
    private fun currentDisplayId(): Int =
        if (Build.VERSION.SDK_INT >= 30) {
            display?.displayId ?: Display.DEFAULT_DISPLAY
        } else {
            windowManager.defaultDisplay.displayId
        }
}
