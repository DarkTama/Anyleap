package dev.anyleap.companion

import android.app.Application
import android.util.Log
import dev.anyleap.companion.data.SessionEvent
import dev.anyleap.companion.data.SoundEvent
import dev.anyleap.companion.data.FavouriteStore
import dev.anyleap.companion.data.FlexNote
import dev.anyleap.companion.data.ForwardingStore
import dev.anyleap.companion.data.HelperState
import dev.anyleap.companion.data.HistoryStore
import dev.anyleap.companion.data.IdentityVault
import dev.anyleap.companion.data.MicEvent
import dev.anyleap.companion.data.MoneyPrefs
import dev.anyleap.companion.data.MoneyStore
import dev.anyleap.companion.data.PairedPcStore
import dev.anyleap.companion.data.WallpaperStore
import dev.anyleap.companion.platform.CompanionNotificationListener
import dev.anyleap.companion.platform.DebugView
import dev.anyleap.companion.platform.Forwarding
import dev.anyleap.companion.platform.HelperControl
import dev.anyleap.companion.platform.KeystoreKeyWrapper
import dev.anyleap.companion.platform.BookLedger
import dev.anyleap.companion.platform.CameraControl
import dev.anyleap.companion.platform.CameraNotices
import dev.anyleap.companion.platform.Downloads
import dev.anyleap.companion.platform.Link
import dev.anyleap.companion.platform.MediaAccess
import dev.anyleap.companion.platform.MediaServer
import dev.anyleap.companion.platform.MicControl
import dev.anyleap.companion.platform.MicNotices
import dev.anyleap.companion.platform.PcRequests
import dev.anyleap.companion.platform.PhoneSoundControl
import dev.anyleap.companion.platform.FlexControl
import dev.anyleap.companion.platform.ScreenControl
import dev.anyleap.companion.platform.ScreenNotices
import dev.anyleap.companion.platform.SoundControl
import dev.anyleap.companion.platform.SoundNotices
import dev.anyleap.companion.platform.MoneyHub
import dev.anyleap.companion.platform.MoneySender
import dev.anyleap.companion.platform.Transfers
import dev.anyleap.companion.platform.WallpaperBitmapCache
import dev.anyleap.companion.ui.money.LockSession
import java.io.File
import kotlin.concurrent.thread
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import uniffi.anyleap_proto.LinkState
import uniffi.anyleap_proto.MoneyBatch
import uniffi.anyleap_proto.MoneyBook
import uniffi.anyleap_proto.MoneyConfigWire
import uniffi.anyleap_proto.certFingerprint
import uniffi.anyleap_proto.generateIdentity

/** Holds the one instance of each store. */
class CompanionApp : Application() {
    val identityVault by lazy {
        IdentityVault(
            filesDir,
            KeystoreKeyWrapper(),
            generate = { generateIdentity().let { it.certDer to it.keyDer } },
            fingerprint = ::certFingerprint,
        )
    }
    val pcStore by lazy { PairedPcStore(File(filesDir, "pcs.json")) }
    /** PCs removed while unreachable that still have to be told. */
    val unpairStore by lazy { PairedPcStore(File(filesDir, "unpairs.json")) }
    /** The apps the user turned off. */
    val forwardingStore by lazy { ForwardingStore(File(filesDir, "blocked.json")) }
    /** Favourite apps pinned to AnyFlex, shared by all Flex display instances. */
    val favouriteStore by lazy { FavouriteStore(File(filesDir, "flex-favourites.json")) }
    /** Whether AnyFlex was seen working on this system version. */
    val flexNote by lazy { FlexNote(File(filesDir, "flex-worked")) }
    /** Private AnyFlex wallpaper copy and dim setting, shared by Settings and all Flex displays. */
    val wallpaperStore by lazy { WallpaperStore(File(filesDir, "flex-wallpaper.jpg"), File(filesDir, "flex-wallpaper.json")) }
    /** Decoded AnyFlex wallpaper cache, one decoded picture per display size. */
    val wallpaperCache by lazy { WallpaperBitmapCache(wallpaperStore) }
    /** How long PCs keep notification history. */
    val historyStore by lazy { HistoryStore(File(filesDir, "history.json")) }
    val link by lazy {
        Link(
            this,
            identityVault,
            pcStore,
            unpairStore,
            forwardingStore,
            lazy { money },
            lazy { transfers },
            lazy { pcRequests },
            lazy { mediaAccess },
            historyStore,
            controlOff = {
                screen.controlOff(it)
                flex.controlOff(it)
            },
            pcGone = {
                camera.on(SessionEvent.Ended(it))
                screen.on(SessionEvent.Ended(it))
                flex.on(SessionEvent.Ended(it))
                sound.on(SoundEvent.Ended(it))
                phoneSound.on(SoundEvent.Ended(it))
                mic.on(MicEvent.Ended(it))
            },
            pcSoundRevoked = { sound.on(SoundEvent.PermissionRevoked(it)) },
            phoneSoundRevoked = { phoneSound.hearRevoked(it) },
            micRevoked = { mic.on(MicEvent.PermissionRevoked(it)) },
        )
    }

    /** The one camera session of this process. */
    val camera: CameraControl by lazy {
        CameraControl(this, { link }) { id -> pcStore.list().find { it.pcId == id }?.name }
    }

    /** The one screen session of this process. */
    val screen: ScreenControl by lazy {
        ScreenControl(
            this, { link }, { id -> pcStore.list().find { it.pcId == id }?.name },
            mayControl = { id -> pcStore.list().find { it.pcId == id }?.mayControl == true },
            sendClipboard = { pcId, text -> link.sendMirrorClipboard(pcId, text) },
        ) {
            if (BuildConfig.HELPER) helper else null
        }
    }

    /** The one Flex through the phone helper, beside a screen session (SPEC-45). */
    val flex: FlexControl by lazy {
        FlexControl(
            this, { link }, { id -> pcStore.list().find { it.pcId == id }?.name },
            mayControl = { id -> pcStore.list().find { it.pcId == id }?.mayControl == true },
            sendClipboard = { pcId, text -> link.sendMirrorClipboard(pcId, text) },
        ) {
            if (BuildConfig.HELPER) helper else null
        }
    }

    /** The one PC sound playback session of this process (SPEC-48). */
    val sound: SoundControl by lazy {
        SoundControl(
            this,
            { link },
            pcName = { id -> pcStore.list().find { it.pcId == id }?.name },
            mayPlay = { id -> pcStore.list().find { it.pcId == id }?.mayPlaySound == true },
            persistAllow = { id -> CoroutineScope(Dispatchers.IO).launch { link.setMayPlaySound(id, true) } },
        )
    }

    /** The phone's sound sent to a PC through the helper (SPEC-50). */
    val phoneSound: PhoneSoundControl by lazy {
        PhoneSoundControl(
            this, { link },
            pcName = { id -> pcStore.list().find { it.pcId == id }?.name },
            mayHear = { id -> pcStore.list().find { it.pcId == id }?.mayHearSound == true },
            persistHear = { id -> CoroutineScope(Dispatchers.IO).launch { link.setMayHearSound(id, true) } },
            pcSoundBusy = {
                sound.state.value.let {
                    it is dev.anyleap.companion.data.SoundState.Asking ||
                        it is dev.anyleap.companion.data.SoundState.Playing ||
                        it is dev.anyleap.companion.data.SoundState.Waiting
                }
            },
            screen = { screen },
            helper = { if (BuildConfig.HELPER) helper else null },
        )
    }

    /** The phone's microphone sent to a PC over the Companion (SPEC-51). */
    val mic: MicControl by lazy {
        MicControl(
            this,
            { link },
            pcName = { id -> pcStore.list().find { it.pcId == id }?.name },
            mayUseMic = { id -> pcStore.list().find { it.pcId == id }?.mayUseMic == true },
            persistMic = { id -> CoroutineScope(Dispatchers.IO).launch { link.setMayUseMic(id, true) } },
        )
    }

    /** What the user lets the PCs see of the photos. */
    val mediaAccess: MediaAccess by lazy { MediaAccess(this) { mode -> link.setMediaAccess(mode) } }
    val mediaServer by lazy { MediaServer(this, mediaAccess) }
    private val downloads by lazy { Downloads(this) { id -> pcStore.list().find { it.pcId == id }?.name } }
    private val pcRequests: PcRequests by lazy {
        PcRequests(this, link, mediaServer, downloads, { link.isLauncherApp(it) }, { camera }, { screen }, { sound }, { phoneSound }, { mic }) { flex }
    }

    /** How many activities of this app are started: a result notice is only needed when none is. */
    private val startedActivities = java.util.concurrent.atomic.AtomicInteger()

    /** The one set of running transfers, outside any activity. */
    val transfers: Transfers by lazy { Transfers(this, link, link.transferable) { startedActivities.get() > 0 } }

    /** What only this phone decides about its Money screens: the lock and the dismissed notices. */
    val moneyPrefs by lazy { MoneyPrefs(File(filesDir, "money-ui.json")) }

    /** Whether Money was opened since the app last went to the background; lost with the process. */
    val moneyLock = LockSession()

    /** Money has its own Keystore key and its own file; not the identity's. */
    val moneyStore by lazy { MoneyStore(filesDir, KeystoreKeyWrapper("anyleap_money"), System::currentTimeMillis) }

    /**
     * The one Money book of this process: the listener and the link may each start the process
     * without an activity, and both come here.
     */
    val money: MoneyHub by lazy {
        MoneyHub(
            store = moneyStore,
            // The records carry `companion-<device id>`, the id a PC knows this phone by.
            open = { bytes ->
                val device = "companion-" + identityVault.loadOrCreate().fingerprint.take(16)
                BookLedger(MoneyBook.open(bytes, device))
            },
            sender = object : MoneySender {
                override fun setConfig(cfg: MoneyConfigWire) = link.setMoneyConfig(cfg)
                override fun sendBatch(pcId: String, batch: MoneyBatch) = link.sendMoneyBatch(pcId, batch)
            },
            // One thing at a time, apart from the link's queue and the main thread.
            scope = CoroutineScope(SupervisorJob() + Dispatchers.IO.limitedParallelism(1)),
            now = System::currentTimeMillis,
            installed = { runCatching { packageManager.getApplicationInfo(it, 0) }.isSuccess },
            readActive = CompanionNotificationListener::readMoney,
            // Counts, durations and result codes only.
            log = { Log.i("AnyLeapMoney", it) },
        )
    }
    val forwarding by lazy { Forwarding(this, forwardingStore, link) }

    /** The phone helper (SPEC-45); only touched with the build flag. */
    val helper by lazy { HelperControl(this) }

    /** A PC to stay linked to, or one still to be told it was removed. */
    val hasLinkWork get() = pcStore.list().isNotEmpty() || unpairStore.list().isNotEmpty()

    /** Set by the notification listener: the system's debugging notice is up. */
    val adbNotice = MutableStateFlow(false)

    /** Set by the link service's monitor; the UI reads it. */
    val debug = MutableStateFlow(DebugView())

    override fun onCreate() {
        super.onCreate()
        registerActivityLifecycleCallbacks(object : ActivityLifecycleCallbacks {
            override fun onActivityStarted(activity: android.app.Activity) { startedActivities.incrementAndGet() }
            override fun onActivityStopped(activity: android.app.Activity) { startedActivities.decrementAndGet() }
            override fun onActivityCreated(activity: android.app.Activity, savedInstanceState: android.os.Bundle?) {}
            override fun onActivityResumed(activity: android.app.Activity) {}
            override fun onActivityPaused(activity: android.app.Activity) {}
            override fun onActivitySaveInstanceState(activity: android.app.Activity, outState: android.os.Bundle) {}
            override fun onActivityDestroyed(activity: android.app.Activity) {}
        })
        // A helper may have outlived the last process: only its own answer says so.
        if (BuildConfig.HELPER) thread { helper.setup.check() }
        // Ongoing "Sending to" notices of a killed process have no transfer behind them any more.
        runCatching { dev.anyleap.companion.platform.TransferNotifier(this).clearLeftovers() }
        // Likewise a camera, screen, or sound question of a killed process: nobody waits for its answer.
        runCatching { CameraNotices(this).cancelAsk() }
        runCatching { ScreenNotices(this).cancelAsk() }
        runCatching { SoundNotices(this).cancelAsk() }
        runCatching { SoundNotices(this).cancelPhoneSoundAsk() }
        runCatching { MicNotices(this).cancelAsk() }
        runCatching { ScreenNotices(this).cancelMirror() }
        val scope = CoroutineScope(Dispatchers.IO)
        if (BuildConfig.HELPER) {
            scope.launch {
                helper.setup.state.map { it == HelperState.Ready }.distinctUntilChanged()
                    .collect { link.setHelperReady(it) }
            }
        }
        // One reader, off the main thread: bursts collapse and the newest set is sent last.
        // A change of the user's choices counts like a change of the notifications.
        scope.launch {
            combine(CompanionNotificationListener.changes, forwardingStore.blocked) { changes, _ -> changes }
                .filter { it > 0 }
                .collect { forwarding.sync() }
        }
        // A PC that comes online gets a fresh list of the installed apps.
        scope.launch {
            link.states.map { states -> states.filterValues { it is LinkState.Online }.keys }
                .distinctUntilChanged()
                .filter { it.isNotEmpty() }
                .collect {
                    forwarding.requestRefresh()
                    link.reportDnd()
                }
        }
    }
}
