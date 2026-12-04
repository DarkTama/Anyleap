package dev.anyleap.companion.platform

import android.content.Context
import android.net.wifi.WifiManager
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import dev.anyleap.companion.data.IdentityVault
import dev.anyleap.companion.data.PairedPc
import dev.anyleap.companion.data.PairedPcStore
import dev.anyleap.companion.data.orderedHosts
import dev.anyleap.companion.data.record
import dev.anyleap.companion.data.rediscovered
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
import uniffi.anyleap_proto.AdbTransport
import uniffi.anyleap_proto.LinkListener
import uniffi.anyleap_proto.LinkState
import uniffi.anyleap_proto.PairProof
import uniffi.anyleap_proto.PcBeaconInfo
import uniffi.anyleap_proto.PcTarget
import uniffi.anyleap_proto.PhoneLink

/** The one link client of the process. Everything that calls into Rust leaves the main thread. */
class Link(
    private val context: Context,
    private val vault: IdentityVault,
    private val store: PairedPcStore,
) : LinkListener {
    private val phone by lazy {
        val identity = vault.loadOrCreate()
        PhoneLink(identity.cert, identity.key, deviceName(), this)
    }
    private val mutableStates = MutableStateFlow<Map<String, LinkState>>(emptyMap())
    val states: StateFlow<Map<String, LinkState>> = mutableStates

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
        scope.launch {
            pcSet.withLock {
                val previous = states.value[pcId]
                mutableStates.update { it + (pcId to state) }
                store.record(pcId, state, previous, System.currentTimeMillis())?.let { name ->
                    mutableRemovedBy.update { it + name }
                }
            }
            if (state is LinkState.Offline) rediscover()
        }
    }

    override fun onRtt(pcId: String, rttMs: UInt) = Unit

    override fun onAdbPresence(pcId: String, transport: AdbTransport?) = Unit

    override fun onWatch(pcId: String, overview: Boolean) = Unit

    fun acknowledgeRemoval() = mutableRemovedBy.update { it.drop(1) }

    /** Gives the link the stored PCs; it keeps unchanged ones connected. */
    suspend fun sync() = withContext(Dispatchers.IO) { pcSet.withLock { setPcs() } }

    private fun setPcs() = phone.setPcs(store.list().map { it.toTarget() })

    /** Retry offline PCs now: network change, screen on, app opened. */
    fun nudge() {
        scope.launch { phone.nudge() }
    }

    /**
     * Pairs, stores the PC and starts linking to it. Not cancellable: once the PC has accepted,
     * the phone must remember it even if the screen is gone.
     */
    suspend fun pair(target: PcTarget, proof: PairProof): PcTarget = withContext(NonCancellable + Dispatchers.IO) {
        val paired = phone.pair(target, proof)
        pcSet.withLock {
            mutableStates.update { it - paired.pcId }
            store.upsert(
                PairedPc(
                    pcId = paired.pcId,
                    name = paired.name,
                    hosts = paired.hosts,
                    port = paired.port.toInt(),
                    fingerprint = paired.fingerprint,
                    lastAddress = paired.hosts.singleOrNull(),
                    pairedAtMs = System.currentTimeMillis(),
                ),
            )
            setPcs()
        }
        paired
    }

    /** Tells an online PC to forget this phone, then forgets the PC. */
    suspend fun unpair(pcId: String) = withContext(NonCancellable + Dispatchers.IO) {
        pcSet.withLock {
            phone.unpair(pcId)
            store.remove(pcId)
            mutableStates.update { it - pcId }
        }
    }

    /** Listens for PC announcements. The multicast lock is held only while listening. */
    suspend fun discover(seconds: Int): List<PcBeaconInfo> = discovering.withLock { listen(seconds) }

    /**
     * A PC whose address changed is found again by its announcement. Only with the screen on:
     * with it off, announcements mostly do not arrive.
     */
    private fun rediscover() {
        if (!context.getSystemService(PowerManager::class.java).isInteractive) return
        // Already listening: that round serves every offline PC.
        if (!discovering.tryLock()) return
        CoroutineScope(Dispatchers.IO).launch {
            try {
                val beacons = listen(3)
                pcSet.withLock {
                    store.rediscovered(beacons)
                    setPcs()
                }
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
