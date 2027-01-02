package dev.anyleap.companion.platform

import android.content.Context
import android.net.wifi.WifiManager
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import android.util.Log
import dev.anyleap.companion.BuildConfig
import dev.anyleap.companion.data.Choices
import dev.anyleap.companion.data.ForwardingStore
import dev.anyleap.companion.data.HistoryStore
import dev.anyleap.companion.data.IdentityVault
import dev.anyleap.companion.data.LinkSignals
import dev.anyleap.companion.data.MAX_CLIPBOARD_NOTE
import dev.anyleap.companion.data.PairedPc
import dev.anyleap.companion.data.PairedPcStore
import dev.anyleap.companion.data.TransferPort
import dev.anyleap.companion.data.choices
import dev.anyleap.companion.data.choosing
import dev.anyleap.companion.data.expireUnpairs
import dev.anyleap.companion.data.forget
import dev.anyleap.companion.data.freshPairing
import dev.anyleap.companion.data.moved
import dev.anyleap.companion.data.orderedHosts
import dev.anyleap.companion.data.record
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import uniffi.anyleap_proto.ActionResult
import uniffi.anyleap_proto.AdbTransport
import uniffi.anyleap_proto.DebugStateWire
import uniffi.anyleap_proto.DirectPeer
import uniffi.anyleap_proto.ForwardingAppWire
import uniffi.anyleap_proto.PhoneOverviewWire
import uniffi.anyleap_proto.ScreenInput
import uniffi.anyleap_proto.LinkListener
import uniffi.anyleap_proto.FromPc
import uniffi.anyleap_proto.FromPhone
import uniffi.anyleap_proto.LinkState
import uniffi.anyleap_proto.MoneyBatch
import uniffi.anyleap_proto.MoneyConfigWire
import uniffi.anyleap_proto.MoneyOp
import uniffi.anyleap_proto.MoneyRecord
import uniffi.anyleap_proto.MoneySourceConfig
import uniffi.anyleap_proto.NotifWire
import uniffi.anyleap_proto.PairProof
import uniffi.anyleap_proto.PcBeaconInfo
import uniffi.anyleap_proto.PcSharing
import uniffi.anyleap_proto.PcSoundPlayer
import uniffi.anyleap_proto.PcTarget
import uniffi.anyleap_proto.PhoneLink
import uniffi.anyleap_proto.TransferAnswer
import uniffi.anyleap_proto.TransferState

/** The one link client of the process. Everything that calls into Rust leaves the main thread. */
class Link(
    private val context: Context,
    private val vault: IdentityVault,
    private val store: PairedPcStore,
    private val unpairs: PairedPcStore,
    private val forwarding: ForwardingStore,
    private val money: Lazy<MoneyHub>,
    private val transfers: Lazy<Transfers>,
    private val requests: Lazy<PcRequests>,
    private val mediaAccess: Lazy<MediaAccess>,
    private val history: HistoryStore,
    /** This PC may no longer control the phone: a session that could ends. */
    private val controlOff: (pcId: String) -> Unit,
    /** A PC was unpaired here or removed this phone: its camera, screen, and sound sessions end. */
    private val pcGone: (pcId: String) -> Unit,
    private val pcSoundRevoked: (pcId: String) -> Unit = {},
    private val phoneSoundRevoked: (pcId: String) -> Unit = {},
    private val micRevoked: (pcId: String) -> Unit = {},
) : LinkListener, TransferPort, RequestPort {
    /** This phone's own certificate fingerprint, once the link has been built. */
    @Volatile var fingerprint: String? = null
        private set

    private val phone by lazy {
        val identity = vault.loadOrCreate()
        fingerprint = identity.fingerprint
        val app = context.packageManager.getPackageInfo(context.packageName, 0)
        PhoneLink(identity.cert, identity.key, deviceName(), app.longVersionCode.toUInt(), app.versionName.orEmpty(), this).also {
            // Before any PC is set: a PC never sees a mode older than the user's choice.
            it.setMediaAccess(mediaAccess.value.mode())
            it.setHistoryDays(history.days.value?.toUShort())
        }
    }
    private val mutableStates = MutableStateFlow<Map<String, LinkState>>(emptyMap())
    val states: StateFlow<Map<String, LinkState>> = mutableStates

    private val mutableTransferable = MutableStateFlow<Set<String>>(emptySet())

    /** The online PCs that speak the transfer version: the only ones a share or a clip goes to. */
    val transferable: StateFlow<Set<String>> = mutableTransferable

    // ponytail: in memory, so a notice is lost if the process dies before the app is opened.
    private val mutableRemovedBy = MutableStateFlow<List<String>>(emptyList())

    /** Names of PCs that removed this phone and have not been announced to the user yet. */
    val removedBy: StateFlow<List<String>> = mutableRemovedBy

    /** Runs one thing at a time, in order, so states are handled as they were reported. */
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO.limitedParallelism(1))

    /** Keeps the link's set of PCs and the stored one in step. */
    private val pcSet = Mutex()

    /** One listener at a time: the beacon port can only be bound once. */
    private val discovering = Mutex()

    /** Called on a link thread: only hand over, never call back into the link from here. */
    override fun onState(pcId: String, state: LinkState) {
        // At once and in the order the link reports: a PC that left gets nothing unasked, and
        // one that comes back asks again.
        if (state !is LinkState.Online && money.isInitialized()) money.value.forget(pcId)
        if (state is LinkState.Removed) pcGone(pcId)
        scope.launch {
            // Before the lock: a newer report must not be applied first and then voided.
            mutableSignals.update { it.state(pcId, state) }
            pcSet.withLock {
                val previous = states.value[pcId]
                mutableStates.update { it + (pcId to state) }
                store.record(pcId, state, previous, System.currentTimeMillis(), unpairs)?.let { name ->
                    mutableRemovedBy.update { it + name }
                }
            }
            // The session is stored before `Online` is reported, so asking now is right.
            val canTransfer = state is LinkState.Online && runCatching { phone.canTransfer(pcId) }.getOrDefault(false)
            mutableTransferable.update { if (canTransfer) it + pcId else it - pcId }
            if (state is LinkState.Offline) hearAnnouncements()
        }
    }

    /** Called on a link thread: only hand over. */
    override fun onAddress(pcId: String, host: String, port: UShort) {
        scope.launch { pcSet.withLock { store.moved(pcId, host, port.toInt()) } }
    }

    override fun onNote(note: String) {
        Log.i("AnyLeapLink", note)
    }

    private val mutableSignals = MutableStateFlow(LinkSignals())
    val signals: StateFlow<LinkSignals> = mutableSignals

    // Through the same queue as the states, so an older "offline" cannot void a newer report.
    private fun signal(change: (LinkSignals) -> LinkSignals) {
        scope.launch { mutableSignals.update(change) }
    }

    override fun onDismiss(pcId: String, id: UInt, key: String) =
        answer("dismiss", pcId, id) { dismiss(key, forwarding::isForwarded) }

    override fun onReply(pcId: String, id: UInt, key: String, text: String) =
        answer("reply", pcId, id) { reply(context, key, text, forwarding::isForwarded) }

    /** The packages the PCs were last told about: a request about any other one is `Gone`. */
    @Volatile private var knownApps: Set<String> = emptySet()

    @Volatile private var launcherApps: Set<String> = emptySet()

    /**
     * The right is read when the request runs, in the same queue as everything else, so a switch
     * turned off a moment ago already counts. Neither the package nor the PC's name is logged.
     */
    override fun onSetForwarding(pcId: String, id: UInt, `package`: String, forwarded: Boolean) =
        answer("set_forwarding", pcId, id) {
            val mayManage = store.list().find { it.pcId == pcId }?.mayManage == true
            decideForwarding(mayManage, `package` in knownApps, forwarding.blocked.value != null) ?: run {
                forwarding.set(`package`, forwarded)
                // A write that failed leaves the old choice standing.
                if (forwarding.isForwarded(`package`) == forwarded) ActionResult.OK else ActionResult.FAILED
            }
        }

    private val dndSystem by lazy { DndSystem(context) }

    /** For requests from a PC that can take time (Do Not Disturb waits for the filter, Money for a save): apart from the serial queue. */
    private val requestScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    /**
     * Every request gets exactly one answer, whatever goes wrong. The name in the notice is the
     * one the phone stored for this PC. Neither it nor anything else about the PC is logged.
     */
    override fun onSetDnd(pcId: String, id: UInt, on: Boolean, askUser: Boolean) {
        requestScope.launch {
            val result = try {
                val name = store.list().find { it.pcId == pcId }?.name ?: "A paired PC"
                dndSystem.dnd.request(name, on, askUser)
            } catch (e: CancellationException) {
                ActionResult.FAILED
            } catch (e: Exception) {
                ActionResult.FAILED
            }
            Log.i("AnyLeapNotif", "action=set_dnd id=$id result=$result")
            runCatching { phone.sendActionResult(pcId, id, result) }
            reportDnd()
        }
    }

    /** Answered from the saved book in the Money queue, which the link's queue never waits for. */
    override fun onMoneySince(pcId: String, epoch: String?, seq: ULong) = money.value.since(pcId, epoch, seq)

    /** Whether the PC may manage the phone's settings is read when the request runs, as for forwarding. */
    override fun onSetMoneySources(
        pcId: String,
        id: UInt,
        `package`: String,
        sources: List<MoneySourceConfig>,
    ) {
        // The right is read here, in the link's queue like onSetForwarding, then the Money queue takes over.
        scope.launch {
            val may = runCatching { mayManage(pcId) }.getOrDefault(false)
            answerMoney("set_money_sources", pcId, id) { money.value.setSources(may, `package`, sources) }
        }
    }

    override fun onCorrectMoney(pcId: String, id: UInt, op: MoneyOp) =
        answerMoney("correct_money", pcId, id) { money.value.correct(op) }

    override fun onAddMoney(pcId: String, id: UInt, records: List<MoneyRecord>) =
        answerMoney("add_money", pcId, id) { money.value.addOlder(records) }

    /** Called on a link thread: handed over, never answered from here. */
    override fun onTransfer(transfer: ULong, state: TransferState) = transfers.value.onTransfer(transfer, state)

    override fun ready(): Boolean = runCatching { phone }.isSuccess

    override fun sendFile(pcId: String, transfer: ULong, head: FromPhone, fd: Int) =
        phone.sendFile(pcId, transfer, head, fd)

    override fun sendText(pcId: String, transfer: ULong, text: String, sensitive: Boolean) =
        phone.sendText(pcId, transfer, text, sensitive)

    override fun cancel(transfer: ULong) = phone.cancelTransfer(transfer)

    /** Called on a link thread: only hands over. Every request gets exactly one answer from [PcRequests]. */
    override fun onPcRequest(pcId: String, request: ULong, what: FromPc) = requests.value.handle(pcId, request, what)

    /** Ids of clipboard texts sent from a mirror, apart from the transfer batches' own. */
    private val mirrorClipboardIds = java.util.concurrent.atomic.AtomicLong(1L shl 63)

    /**
     * A phone clipboard copy seen during a Mirror or Flex that may control it (SPEC-45): sent to
     * that PC as text so its clipboard takes it. Never logged, and bounded in size.
     */
    fun sendMirrorClipboard(pcId: String, text: String) {
        if (text.isEmpty() || text.toByteArray().size > MAX_CLIPBOARD_NOTE) return
        if (!runCatching { phone.canTransfer(pcId) }.getOrDefault(false)) return
        // Never stored in Windows Clipboard History or Cloud Clipboard, nor re-synced by KVM.
        phone.sendText(pcId, mirrorClipboardIds.getAndIncrement().toULong(), text, true)
    }

    override fun onFileCopied(request: ULong, complete: Boolean) = requests.value.fileCopied(request, complete)

    override fun onRequestGone(request: ULong) = requests.value.gone(request)

    override fun onVideoBehind(request: ULong) = requests.value.videoBehind(request)

    override fun onVideoLost(request: ULong) = requests.value.videoLost(request)

    override fun onScreenInput(request: ULong, input: ScreenInput) = requests.value.screenInput(request, input)

    /** Whether the phone helper answers, for what the PCs that may control the phone show. */
    @Volatile private var helperReady = false

    fun setHelperReady(ready: Boolean) {
        helperReady = ready
        // Not a reason to build the link: without a PC nobody is told.
        if (store.list().isNotEmpty()) scope.launch { pcSet.withLock { setPcs() } }
    }

    override fun answerFile(request: ULong, fd: Int, size: ULong?, mime: String) = phone.answerFile(request, fd, size, mime)

    override fun answerBytes(request: ULong, bytes: ByteArray, mime: String) = phone.answerBytes(request, bytes, mime)

    /** The connected address and certificate pin of an online PC (SPEC-52). */
    override fun directPeer(pcId: String): DirectPeer? = runCatching { phone.directPeer(pcId) }.getOrNull()

    override fun answerList(request: ULong, version: String, items: List<uniffi.anyleap_proto.MediaItemWire>) =
        phone.answerList(request, version, items)

    override fun answerNot(request: ULong, why: TransferAnswer) = phone.answerNot(request, why)

    override fun answerCameras(request: ULong, cameras: List<uniffi.anyleap_proto.CameraWire>) =
        phone.answerCameras(request, cameras)

    override fun answerSound(request: ULong, player: PcSoundPlayer) =
        phone.answerSound(request, player)

    override fun acceptFile(request: ULong, fd: Int) = phone.acceptFile(request, fd)

    override fun confirmFile(request: ULong, saved: Boolean) = phone.confirmFile(request, saved)

    /** What the PCs may see of the photos. Not for the main thread. */
    fun setMediaAccess(mode: uniffi.anyleap_proto.MediaMode) = phone.setMediaAccess(mode)

    /** Whether the PCs were last sent this package with a launcher entry. */
    fun isLauncherApp(pkg: String): Boolean = pkg in launcherApps

    /** Exactly one answer, also when the book throws. Apart from the link's queue: a save can be slow. */
    private fun answerMoney(name: String, pcId: String, id: UInt, action: suspend () -> ActionResult) {
        requestScope.launch {
            val result = try {
                action()
            } catch (e: CancellationException) {
                ActionResult.FAILED
            } catch (e: Exception) {
                ActionResult.FAILED
            }
            Log.i("AnyLeapNotif", "action=$name id=$id result=$result")
            runCatching { phone.sendActionResult(pcId, id, result) }
        }
    }

    /** Whether this PC may manage the phone's settings. */
    private fun mayManage(pcId: String): Boolean = store.list().find { it.pcId == pcId }?.mayManage == true

    /** The Money settings every connected PC (and each one that connects) is told. */
    fun setMoneyConfig(cfg: MoneyConfigWire) = phone.setMoneyConfig(cfg)

    fun sendMoneyBatch(pcId: String, batch: MoneyBatch) = phone.sendMoneyBatch(pcId, batch)

    /**
     * Tells the PCs the phone's Do Not Disturb state, once it is known, and drops the question to
     * the user when it is no longer needed. In the serial queue, so the newest read is sent last.
     */
    fun reportDnd() {
        scope.launch {
            runCatching {
                val filter = dndSystem.filter()
                if (requestNoticeObsolete(filter)) dndSystem.cancelNotice()
                dndWire(filter, dndSystem.access())?.let { phone.setDndState(it) }
            }
        }
    }

    // Off the link thread. Neither the key nor the text is logged.
    private fun answer(name: String, pcId: String, id: UInt, action: () -> ActionResult) {
        scope.launch {
            // Whatever goes wrong, the PC gets an answer instead of waiting for its timeout.
            val result = runCatching(action).getOrDefault(ActionResult.FAILED)
            Log.i("AnyLeapNotif", "action=$name id=$id result=$result")
            phone.sendActionResult(pcId, id, result)
        }
    }

    override fun onRtt(pcId: String, rttMs: UInt) = signal { it.rtt(pcId, rttMs.toInt()) }

    override fun onAdbPresence(pcId: String, transport: AdbTransport?) {
        signal { it.presence(pcId, transport) }
        if (transport == AdbTransport.WIFI) {
            scope.launch {
                pcSet.withLock {
                    store.list().find { it.pcId == pcId && !it.usedWifiDebugging }
                        ?.let { store.upsert(it.copy(usedWifiDebugging = true)) }
                }
            }
        }
    }

    override fun onWatch(pcId: String, overview: Boolean) = signal { it.watch(pcId, overview) }

    /** The list of apps and whether each is forwarded. Does not block: not for the main thread. */
    fun setForwardingApps(apps: List<ForwardingAppWire>) {
        knownApps = apps.mapTo(HashSet()) { it.`package` }
        launcherApps = apps.filter { it.launcher }.mapTo(HashSet()) { it.`package` }
        phone.setForwardingApps(apps)
    }

    fun sendOverview(overview: PhoneOverviewWire) {
        scope.launch { phone.sendOverview(overview) }
    }

    /** Does not block, but the first use builds the link: not for the main thread. */
    fun setNotifications(items: List<NotifWire>) = phone.setNotifications(items)

    fun sendDebugState(state: DebugStateWire) {
        scope.launch { phone.sendDebugState(state) }
    }

    /** Latency is only sampled while somebody looks at it. */
    fun setRttReporting(on: Boolean) {
        scope.launch { phone.setRttReporting(on) }
    }

    fun acknowledgeRemoval() = mutableRemovedBy.update { it.drop(1) }

    /** Gives the link the stored PCs; it keeps unchanged ones connected. */
    suspend fun sync() = withContext(Dispatchers.IO) { pcSet.withLock { setPcs() } }

    private fun setPcs() {
        // Before the PCs, so a new session never starts without being told its right.
        phone.setManagers(store.list().filter { it.mayManage }.map { it.pcId })
        // Only a build with the helper says who may control: a PC offers nothing otherwise.
        // `flex` says this build carries Flex through the helper (SPEC-45).
        // `sound` says the helper build carries the mirror server's audio path (SPEC-50).
        // `mic` is true in every build (SPEC-51); the core sends it only to protocol 15 PCs.
        val helperBuild = BuildConfig.HELPER
        phone.setControl(
            store.list().filter { helperBuild && it.mayControl }.map { it.pcId },
            helperBuild && helperReady,
            helperBuild,
            helperBuild,
            true,
        )
        // Likewise what it is sent: until the core is told, a PC is sent nothing.
        phone.setSharing(store.list().map { PcSharing(it.pcId, it.sendNotifications, it.sendMoney, it.sendPhotos) })
        phone.setPcs(store.list().map { it.toTarget() })
        unpairs.expireUnpairs(System.currentTimeMillis())
        phone.setPendingUnpairs(unpairs.list().map { it.toTarget() })
    }

    /** Retry offline PCs now: network change, screen on, app opened. */
    fun nudge() {
        scope.launch {
            // Also the moment to give up on removals older than 30 days.
            pcSet.withLock { setPcs() }
            phone.nudge()
        }
    }

    /**
     * Pairs, stores the PC and starts linking to it. Not cancellable: once the PC has accepted,
     * the phone must remember it even if the screen is gone.
     */
    suspend fun pair(target: PcTarget, proof: PairProof): PcTarget = withContext(NonCancellable + Dispatchers.IO) {
        val paired = phone.pair(target, proof)
        pcSet.withLock {
            mutableStates.update { it - paired.pcId }
            val known = (store.list() + unpairs.list()).find { it.pcId == paired.pcId }
            // Paired again: an old removal still waiting must not be delivered.
            unpairs.remove(paired.pcId)
            store.upsert(
                freshPairing(PairedPc(
                    pcId = paired.pcId,
                    name = paired.name,
                    hosts = paired.hosts,
                    port = paired.port.toInt(),
                    fingerprint = paired.fingerprint,
                    lastAddress = paired.hosts.singleOrNull(),
                    pairedAtMs = System.currentTimeMillis(),
                ), known),
            )
            setPcs()
        }
        // Paired again, so the permission is off.
        controlOff(paired.pcId)
        paired
    }

    /** Lets the PC change settings, or not. Takes effect for a request that arrives from now on. */
    suspend fun setMayManage(pcId: String, on: Boolean) = withContext(Dispatchers.IO) {
        pcSet.withLock {
            store.list().find { it.pcId == pcId }?.let { store.upsert(it.copy(mayManage = on)) }
            setPcs()
        }
    }

    /** Lets the PC play its sound on this phone (SPEC-48). Turning it off stops any active playback. */
    suspend fun setMayPlaySound(pcId: String, on: Boolean) = withContext(NonCancellable + Dispatchers.IO) {
        pcSet.withLock {
            store.list().find { it.pcId == pcId }?.let { store.upsert(it.copy(mayPlaySound = on)) }
        }
        if (!on) pcSoundRevoked(pcId)
    }

    /** Lets the PC receive the phone's sound alone (SPEC-50). Off ends that PC's sound at once. */
    suspend fun setMayHearSound(pcId: String, on: Boolean) = withContext(NonCancellable + Dispatchers.IO) {
        pcSet.withLock {
            store.list().find { it.pcId == pcId }?.let { store.upsert(it.copy(mayHearSound = on)) }
        }
        if (!on) phoneSoundRevoked(pcId)
    }

    /** Lets the PC use this phone's microphone (SPEC-51). Off ends that PC's session at once. */
    suspend fun setMayUseMic(pcId: String, on: Boolean) = withContext(NonCancellable + Dispatchers.IO) {
        pcSet.withLock {
            store.list().find { it.pcId == pcId }?.let { store.upsert(it.copy(mayUseMic = on)) }
        }
        if (!on) micRevoked(pcId)
    }

    /** Lets the PC control the phone, or not. Off ends a running session at once. */
    suspend fun setMayControl(pcId: String, on: Boolean) = withContext(NonCancellable + Dispatchers.IO) {
        pcSet.withLock {
            store.list().find { it.pcId == pcId }?.let { store.upsert(it.copy(mayControl = on)) }
            setPcs()
        }
        if (!on) controlOff(pcId)
    }

    /**
     * The user's answer for one PC: stored, then handed to the core, which stops sending what is
     * off at once. [change] gets what is stored at that moment. [mayManage] is left as it is unless given.
     */
    suspend fun setSharing(pcId: String, mayManage: Boolean? = null, change: (Choices) -> Choices) = withContext(NonCancellable + Dispatchers.IO) {
        pcSet.withLock {
            store.list().find { it.pcId == pcId }?.let { store.upsert(it.choosing(change(it.choices()), mayManage ?: it.mayManage)) }
            setPcs()
        }
    }

    /** How long PCs keep notification history; null leaves it to each PC. */
    suspend fun setHistoryDays(days: Int?) = withContext(NonCancellable + Dispatchers.IO) {
        if (history.set(days)) phone.setHistoryDays(days?.toUShort())
    }

    /** Forgets the PC. If it cannot be told now, the link keeps trying for 30 days. */
    suspend fun unpair(pcId: String) = withContext(NonCancellable + Dispatchers.IO) {
        pcSet.withLock {
            val told = phone.unpair(pcId)
            forget(store, unpairs, pcId, told, System.currentTimeMillis())
            if (money.isInitialized()) money.value.forget(pcId)
            pcGone(pcId)
            setPcs()
            mutableStates.update { it - pcId }
            mutableSignals.update { it.state(pcId, LinkState.Removed) }
        }
    }

    /** Listens for PC announcements. The multicast lock is held only while listening. */
    suspend fun discover(seconds: Int): List<PcBeaconInfo> = discovering.withLock { listen(seconds) }

    /**
     * With the screen on, lets the PCs' broadcasts in for a moment: the link's own socket hears
     * them and acts on them. With it off, only what a PC sends to this phone directly arrives.
     */
    private fun hearAnnouncements() {
        if (!context.getSystemService(PowerManager::class.java).isInteractive) return
        // Already listening: that round serves every offline PC.
        if (!discovering.tryLock()) return
        CoroutineScope(Dispatchers.IO).launch {
            try {
                listen(3)
            } finally {
                discovering.unlock()
            }
        }
    }

    private suspend fun listen(seconds: Int): List<PcBeaconInfo> = withContext(Dispatchers.IO) {
        val lock = context.getSystemService(WifiManager::class.java).createMulticastLock("anyleap-discovery")
        lock.acquire()
        try {
            phone.discover(seconds.toUInt())
        } finally {
            lock.release()
        }
    }

    suspend fun fingerprintOf(host: String, port: Int): String =
        withContext(Dispatchers.IO) { phone.fetchFingerprint(host, port.toUShort()) }

    private fun deviceName(): String =
        Settings.Global.getString(context.contentResolver, Settings.Global.DEVICE_NAME)?.takeIf { it.isNotBlank() }
            ?: Build.MODEL
}

private fun PairedPc.toTarget() = PcTarget(pcId, name, orderedHosts(), port.toUShort(), fingerprint)
