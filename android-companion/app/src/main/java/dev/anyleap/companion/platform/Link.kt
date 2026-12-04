package dev.anyleap.companion.platform

import android.content.Context
import android.net.wifi.WifiManager
import android.os.Build
import android.provider.Settings
import dev.anyleap.companion.data.IdentityVault
import dev.anyleap.companion.data.PairedPc
import dev.anyleap.companion.data.PairedPcStore
import dev.anyleap.companion.data.orderedHosts
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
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

    /** One listener at a time: the beacon port can only be bound once. */
    private val discovering = Mutex()

    override fun onState(pcId: String, state: LinkState) = mutableStates.update { it + (pcId to state) }

    /** Gives the link the stored PCs; it keeps unchanged ones connected. */
    suspend fun sync() = withContext(Dispatchers.IO) { setPcs() }

    private fun setPcs() = phone.setPcs(store.list().map { it.toTarget() })

    /**
     * Pairs, stores the PC and starts linking to it. Not cancellable: once the PC has accepted,
     * the phone must remember it even if the screen is gone.
     */
    suspend fun pair(target: PcTarget, proof: PairProof): PcTarget = withContext(NonCancellable + Dispatchers.IO) {
        val paired = phone.pair(target, proof)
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
        mutableStates.update { it - paired.pcId }
        setPcs()
        paired
    }

    /** Listens for PC announcements. The multicast lock is held only while listening. */
    suspend fun discover(seconds: Int): List<PcBeaconInfo> = discovering.withLock {
        withContext(Dispatchers.IO) {
            val lock = context.getSystemService(WifiManager::class.java).createMulticastLock("anyleap-discovery")
            lock.acquire()
            try {
                phone.discover(seconds.toUInt())
            } finally {
                lock.release()
            }
        }
    }

    suspend fun fingerprintOf(host: String, port: Int): String =
        withContext(Dispatchers.IO) { phone.fetchFingerprint(host, port.toUShort()) }

    private fun deviceName(): String =
        Settings.Global.getString(context.contentResolver, Settings.Global.DEVICE_NAME)?.takeIf { it.isNotBlank() }
            ?: Build.MODEL
}

private fun PairedPc.toTarget() = PcTarget(pcId, name, orderedHosts(), port.toUShort(), fingerprint)
