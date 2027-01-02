package dev.anyleap.companion.platform

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.util.Log
import dev.anyleap.companion.data.PortSearch
import java.net.NetworkInterface
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledExecutorService
import uniffi.anyleap_proto.adbAnswers

const val CONNECT_TYPE = "_adb-tls-connect._tcp"
const val PAIRING_TYPE = "_adb-tls-pairing._tcp"
private const val TAG = "AnyLeapDebug"
private const val RETRY_MS = 5_000L
private const val MAX_RETRY_MS = 60_000L
/** More announcements than this waiting to be resolved: the further ones are dropped. */
private const val MAX_WAITING = 16

private fun looks(name: String): ScheduledExecutorService =
    Executors.newSingleThreadScheduledExecutor { Thread(it, name).apply { isDaemon = true } }

/** A silent listener holds its thread for a second: the monitor and the set-up do not share one. */
private val monitorLooks = looks("adb-port")
val setupLooks = looks("adb-port-setup")

/** Whether the listener on [port] of this phone answers as `adbd` does. Nothing secret is sent. */
fun answersAsAdbd(port: Int): Boolean = adbAnswers(port.toUShort())

/**
 * Finds this phone's own port of [type] among the announcements on the network, then stops
 * looking. The list may hold dead ports, so one only counts once [answers] says so; until then it
 * keeps looking. [stop] forgets the port, so the caller starts again when debugging is toggled.
 */
class DebugPortFinder(
    context: Context,
    private val type: String = CONNECT_TYPE,
    answers: (Int) -> Boolean = ::answersAsAdbd,
    executor: ScheduledExecutorService = monitorLooks,
    private val onPort: (Int?) -> Unit,
) {
    private val nsd = context.getSystemService(NsdManager::class.java)
    private var discovery: NsdManager.DiscoveryListener? = null

    // One resolve at a time: the system refuses a second one while one runs.
    private val waiting = ArrayDeque<NsdServiceInfo>()
    private var resolving = false
    private val search = PortSearch(answers, executor, RETRY_MS, MAX_RETRY_MS, ::found)
    /** The port each announced service was resolved to, to forget it when the service goes. */
    private val ports = HashMap<String, Int>()

    @Synchronized
    fun start() {
        if (discovery != null) return
        val listener = object : NsdManager.DiscoveryListener {
            override fun onServiceFound(info: NsdServiceInfo) = enqueue(info)
            override fun onServiceLost(info: NsdServiceInfo) = lost(info.serviceName)
            override fun onDiscoveryStarted(serviceType: String) = Unit
            override fun onDiscoveryStopped(serviceType: String) = Unit
            override fun onStartDiscoveryFailed(serviceType: String, error: Int) {
                Log.w(TAG, "discovery failed error=$error")
            }
            override fun onStopDiscoveryFailed(serviceType: String, error: Int) = Unit
        }
        // Refused without local network access (Android 17+).
        if (runCatching { nsd.discoverServices(type, NsdManager.PROTOCOL_DNS_SD, listener) }.isSuccess) {
            discovery = listener
        }
    }

    @Synchronized
    fun stop() {
        halt()
        onPort(null)
    }

    private fun halt() {
        discovery?.let { runCatching { nsd.stopServiceDiscovery(it) } }
        discovery = null
        waiting.clear()
        ports.clear()
        search.stop()
    }

    @Synchronized
    private fun found(port: Int) {
        // Stopped in the meantime: the port belongs to nobody.
        if (discovery == null) return
        halt()
        onPort(port)
    }

    @Synchronized
    private fun lost(name: String) {
        waiting.removeAll { it.serviceName == name }
        ports.remove(name)?.let(search::lose)
    }

    @Synchronized
    private fun enqueue(info: NsdServiceInfo) {
        if (waiting.size >= MAX_WAITING) return
        waiting.addLast(info)
        resolveNext()
    }

    @Synchronized
    private fun resolveNext() {
        if (resolving) return
        val next = waiting.removeFirstOrNull() ?: return
        resolving = true
        @Suppress("DEPRECATION")
        nsd.resolveService(next, object : NsdManager.ResolveListener {
            override fun onServiceResolved(info: NsdServiceInfo) = done(info)
            override fun onResolveFailed(info: NsdServiceInfo, error: Int) = done(null)
        })
    }

    @Synchronized
    private fun done(info: NsdServiceInfo?) {
        resolving = false
        // Other phones announce the same service: only our own address counts.
        @Suppress("DEPRECATION")
        if (discovery != null && info != null && info.host in ownAddresses()) {
            // The same service at another port: the old one is gone.
            ports.put(info.serviceName, info.port)?.takeIf { it != info.port }?.let(search::lose)
            search.offer(info.port)
        }
        resolveNext()
    }

    private fun ownAddresses() = runCatching {
        NetworkInterface.getNetworkInterfaces().toList().flatMap { it.inetAddresses.toList() }
    }.getOrDefault(emptyList())
}
