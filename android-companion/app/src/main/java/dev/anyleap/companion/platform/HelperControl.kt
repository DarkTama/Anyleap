package dev.anyleap.companion.platform

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.Build
import android.os.SystemClock
import android.provider.Settings
import android.util.Log
import dev.anyleap.companion.BuildConfig
import dev.anyleap.companion.data.DirectEndpoint
import dev.anyleap.companion.data.FlexAsk
import dev.anyleap.companion.data.FlexCommand
import dev.anyleap.companion.data.HelperFiles
import dev.anyleap.companion.data.HelperPhone
import dev.anyleap.companion.data.HelperSession
import dev.anyleap.companion.data.HelperSetup
import dev.anyleap.companion.data.HelperState
import dev.anyleap.companion.data.HelperWord
import dev.anyleap.companion.data.MirrorWant
import dev.anyleap.companion.data.OwnAdb
import dev.anyleap.companion.data.ShellProof
import dev.anyleap.companion.data.Wake
import dev.anyleap.companion.data.adbPublicKeyOf
import dev.anyleap.companion.data.isOwnWifi
import dev.anyleap.companion.data.networkId
import dev.anyleap.companion.data.newAdbKey
import dev.anyleap.companion.data.portInUse
import dev.anyleap.companion.data.searchLoopback
import dev.anyleap.companion.data.wakeForLookAgain
import java.net.InetAddress
import java.net.Socket
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.TimeUnit
import kotlin.concurrent.thread
import kotlinx.coroutines.channels.Channel
import uniffi.anyleap_proto.ShellCheck
import uniffi.anyleap_proto.adbCertificate
import uniffi.anyleap_proto.adbPair
import uniffi.anyleap_proto.adbRefreshKey
import uniffi.anyleap_proto.adbStartHelper

private const val TAG = "AnyLeapHelper"
private const val SEARCH_MS = 4_000L
private const val LOOK_MS = 100L
private val SEARCH_PORTS = 30_000..65_535
private const val SETTLE_MS = 1_500L
/** Hidden from the SDK as a constant; the value of `Settings.Global.ADB_WIFI_ENABLED`. */
const val WIFI_SETTING = "adb_wifi_enabled"

/** The range [address] is in. */
private fun subnet(address: InetAddress, bits: Int): InetAddress {
    val bytes = address.address
    for (i in bytes.indices) {
        val keep = (bits - i * 8).coerceIn(0, 8)
        bytes[i] = (bytes[i].toInt() and (0xff shl (8 - keep))).toByte()
    }
    return InetAddress.getByAddress(bytes)
}

/** [HelperSetup] on this phone (SPEC-45). Made once per process, and only with the build flag. */
class HelperControl(private val context: Context) : HelperPhone {
    private val notice = PairingNotice(context)

    /** What the page tells [HelperKeeper]. */
    val wakes = Channel<Wake>(Channel.UNLIMITED)

    val setup = HelperSetup(
        enabled = BuildConfig.HELPER,
        supported = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R,
        files = HelperFiles(context.noBackupFilesDir, KeystoreKeyWrapper("anyleap_adb_wrap")),
        phone = this,
        newKey = ::newAdbKey,
        onState = { state: HelperState ->
            Log.i(TAG, "state $state")
            notice.show(state)
        },
        // Words and result codes only.
        log = { Log.i(TAG, it) },
        clock = SystemClock::elapsedRealtime,
        own = OwnAdb.shared,
    )

    private val connectivity = context.getSystemService(ConnectivityManager::class.java)

    /** Also brings back a notice that was swiped away. */
    fun begin() {
        setup.begin()
        refreshNotice()
    }

    fun refreshNotice() = notice.show(setup.state.value)

    /** The helper answered at the last look: it can be asked for the screen. */
    val ready: Boolean get() = setup.state.value == HelperState.Ready

    /** The mirror server's packets on a connection that ends it when closed, or null. Blocks. */
    fun openScreen(want: MirrorWant): Socket? =
        setup.running()?.let { (port, token) -> HelperSession(port, token).mirror(want) }

    /** The same for a Flex. Blocks. */
    fun openFlex(ask: FlexAsk): Socket? =
        setup.running()?.let { (port, token) -> HelperSession(port, token).flex(ask) }

    /** The running mirror's sound (SPEC-50). Blocks until the helper answers. */
    fun openMirrorAudio(): Socket? =
        setup.running()?.let { (port, token) -> HelperSession(port, token).mirrorAudio() }

    /** An audio-only server's sound (SPEC-50). Blocks until the helper answers. */
    fun openSound(): Socket? =
        setup.running()?.let { (port, token) -> HelperSession(port, token).sound() }

    /** An audio-only server's sound directly on the PC's TLS connection (SPEC-52). Blocks. */
    fun openDirectSound(endpoint: DirectEndpoint): Socket? =
        setup.running()?.let { (port, token) -> HelperSession(port, token).directSound(endpoint) }

    /** The running mirror's sound directly on the PC's TLS connection (SPEC-52). Blocks. */
    fun openDirectMirrorAudio(endpoint: DirectEndpoint): Socket? =
        setup.running()?.let { (port, token) -> HelperSession(port, token).directMirrorAudio(endpoint) }

    /** The mirror server's pictures directly on the PC's TLS connection (SPEC-52). Blocks. */
    fun openDirectMirror(endpoint: DirectEndpoint, want: MirrorWant): Socket? =
        setup.running()?.let { (port, token) -> HelperSession(port, token).directMirror(endpoint, want) }

    /** The same for a Flex (SPEC-52). Blocks. */
    fun openDirectFlex(endpoint: DirectEndpoint, ask: FlexAsk): Socket? =
        setup.running()?.let { (port, token) -> HelperSession(port, token).directFlex(endpoint, ask) }

    /** What the helper says to a command for its Flex, or null without one. Blocks. */
    fun flexDo(command: FlexCommand): String? =
        setup.running()?.let { (port, token) -> HelperSession(port, token).flexDo(command) }

    /** After a stream that failed or ended by itself: the state follows. Returns at once. */
    fun lookAgain() {
        thread {
            val before = setup.state.value
            setup.check()
            val wake = wakeForLookAgain(before, setup.state.value)
            if (wake != null) wakes.trySend(wake)
        }
    }

    /** **Start now** on the page: the user is looking, so Android may ask. Blocks. */
    fun startNow() {
        setup.restart(asked = true)
        wakes.trySend(Wake.Tap)
    }

    /** The switch **Start by itself**, [tap] from [HelperSetup.tapped]. Blocks. */
    fun setStartByItself(on: Boolean, tap: Long) {
        setup.setStartByItself(on, tap)
        wakes.trySend(Wake.Switch)
    }

    override fun canNotify() = notice.canShow()

    private fun on(setting: String) = Settings.Global.getInt(context.contentResolver, setting, 0) == 1

    override fun wifiDebugging() = on(WIFI_SETTING)

    override fun usbDebugging() = on(Settings.Global.ADB_ENABLED)

    override fun developerOptions() = on(Settings.Global.DEVELOPMENT_SETTINGS_ENABLED)

    override fun setWifiDebugging(on: Boolean): Boolean {
        try {
            Settings.Global.putInt(context.contentResolver, WIFI_SETTING, if (on) 1 else 0)
        } catch (e: SecurityException) {
            return false
        }
        // Android sets it back on a network that is not allowed, a moment after the write.
        SystemClock.sleep(SETTLE_MS)
        return wifiDebugging() == on
    }

    /** The LAN, also with another network as the default one. */
    @Suppress("DEPRECATION")
    private fun wifiNetwork(): Network? = connectivity.allNetworks.firstOrNull {
        val can = connectivity.getNetworkCapabilities(it) ?: return@firstOrNull false
        isOwnWifi(
            can.hasTransport(NetworkCapabilities.TRANSPORT_WIFI),
            can.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN),
        )
    }

    override fun wifi() = wifiNetwork() != null

    override fun network(): String? {
        val link = wifiNetwork()?.let(connectivity::getLinkProperties) ?: return null
        return networkId(
            link.routes.mapNotNull { route -> route.gateway?.takeIf { route.isDefaultRoute }?.hostAddress },
            link.linkAddresses.map { "${subnet(it.address, it.prefixLength).hostAddress}/${it.prefixLength}" },
            link.domains,
        )
    }

    override fun apk(): String = context.applicationInfo.sourceDir

    override fun rightHeld() =
        context.checkSelfPermission(Manifest.permission.WRITE_SECURE_SETTINGS) == PackageManager.PERMISSION_GRANTED

    /** Old announcements stay listed: only a port somebody holds can be the open dialog's. */
    override fun pairingPort(tried: Set<Int>): Int? =
        announced(PAIRING_TYPE, { false }) { it !in tried && portInUse(it) }

    override fun connectPort(cancelled: () -> Boolean): Int? =
        announced(CONNECT_TYPE, cancelled, ::answersAsAdbd)
            ?: searchLoopback(SEARCH_PORTS, cancelled, answers = ::answersAsAdbd)

    override fun pair(port: Int, code: String, key: ByteArray) = own {
        adbPair(port.toUShort(), code, adbCertificate(key), key, adbPublicKeyOf(key))
    }

    // The call that noted it has returned: the command waits for the provider.
    private val check = object : ShellCheck {
        override fun seen(nonce: String) = ShellProof.shared.seen(nonce)
    }

    override fun start(port: Int, key: ByteArray, token: String, limitMs: Long): Int = own {
        adbStartHelper(port.toUShort(), adbCertificate(key), key, apk(), token, check, limitMs.toUInt()).toInt()
    }

    override fun refreshKey(port: Int, key: ByteArray) = own {
        adbRefreshKey(port.toUShort(), adbCertificate(key), key, check)
    }

    override fun ask(port: Int, token: ByteArray, word: HelperWord) = HelperSession(port, token).ask(word)

    /** The debugging notice these raise is the Companion's own. */
    private fun <T> own(block: () -> T): T = OwnAdb.shared.during(SystemClock::elapsedRealtime, block)

    private fun announced(type: String, cancelled: () -> Boolean, answers: (Int) -> Boolean): Int? {
        val found = ArrayBlockingQueue<Int>(1)
        val finder = DebugPortFinder(context, type, answers, setupLooks) { port -> if (port != null) found.offer(port) }
        finder.start()
        try {
            var left = SEARCH_MS
            while (left > 0 && !cancelled()) {
                found.poll(LOOK_MS, TimeUnit.MILLISECONDS)?.let { return it }
                left -= LOOK_MS
            }
            return null
        } finally {
            finder.stop()
        }
    }
}
