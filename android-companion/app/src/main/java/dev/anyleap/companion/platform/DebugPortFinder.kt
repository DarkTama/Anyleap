package dev.anyleap.companion.platform

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.util.Log
import java.net.NetworkInterface

private const val SERVICE_TYPE = "_adb-tls-connect._tcp"
private const val TAG = "AnyLeapDebug"

/** Finds this phone's own wireless debugging port among the announcements on the network. */
class DebugPortFinder(context: Context, private val onPort: (Int?) -> Unit) {
    private val nsd = context.getSystemService(NsdManager::class.java)
    private var discovery: NsdManager.DiscoveryListener? = null

    // One resolve at a time: the system refuses a second one while one runs.
    private val waiting = ArrayDeque<NsdServiceInfo>()
    private var resolving = false

    @Synchronized
    fun start() {
        if (discovery != null) return
        val listener = object : NsdManager.DiscoveryListener {
            override fun onServiceFound(info: NsdServiceInfo) = enqueue(info)
            override fun onServiceLost(info: NsdServiceInfo) = Unit
            override fun onDiscoveryStarted(serviceType: String) = Unit
            override fun onDiscoveryStopped(serviceType: String) = Unit
            override fun onStartDiscoveryFailed(serviceType: String, error: Int) {
                Log.w(TAG, "discovery failed error=$error")
            }
            override fun onStopDiscoveryFailed(serviceType: String, error: Int) = Unit
        }
        // Refused without local network access (Android 17+).
        if (runCatching { nsd.discoverServices(SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, listener) }.isSuccess) {
            discovery = listener
        }
    }

    @Synchronized
    fun stop() {
        discovery?.let { runCatching { nsd.stopServiceDiscovery(it) } }
        discovery = null
        waiting.clear()
        onPort(null)
    }

    @Synchronized
    private fun enqueue(info: NsdServiceInfo) {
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
        if (discovery != null && info != null && info.host in ownAddresses()) onPort(info.port)
        resolveNext()
    }

    private fun ownAddresses() = runCatching {
        NetworkInterface.getNetworkInterfaces().toList().flatMap { it.inetAddresses.toList() }
    }.getOrDefault(emptyList())
}
