package dev.anyleap.companion.platform

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.os.SystemClock
import android.provider.Settings
import android.util.Log
import dev.anyleap.companion.BuildConfig
import dev.anyleap.companion.data.HelperFiles
import dev.anyleap.companion.data.HelperPhone
import dev.anyleap.companion.data.HelperSession
import dev.anyleap.companion.data.HelperSetup
import dev.anyleap.companion.data.HelperState
import dev.anyleap.companion.data.HelperWord
import dev.anyleap.companion.data.OwnAdb
import dev.anyleap.companion.data.adbPublicKeyOf
import dev.anyleap.companion.data.newAdbKey
import dev.anyleap.companion.data.portInUse
import dev.anyleap.companion.data.searchLoopback
import dev.anyleap.companion.data.within
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.TimeUnit
import uniffi.anyleap_proto.ShellCheck
import uniffi.anyleap_proto.adbCertificate
import uniffi.anyleap_proto.adbPair
import uniffi.anyleap_proto.adbStartHelper

private const val TAG = "AnyLeapHelper"
private const val SEARCH_MS = 4_000L
private const val LOOK_MS = 100L
private const val SEEN_MS = 900L
private val SEARCH_PORTS = 30_000..65_535
private const val CHECK_SETTING = "anyleap_shell_check"

/** [HelperSetup] on this phone (SPEC-45). Made once per process, and only with the build flag. */
class HelperControl(private val context: Context) : HelperPhone {
    private val notice = PairingNotice(context)

    val setup = HelperSetup(
        enabled = BuildConfig.HELPER,
        supported = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R,
        files = HelperFiles(context.noBackupFilesDir, KeystoreKeyWrapper("anyleap_adb_wrap")),
        phone = this,
        newKey = ::newAdbKey,
        onState = { state: HelperState ->
            Log.i(TAG, "state $state")
            // Ready is also what every start of the app finds: only the set-up announces it.
            if (state == HelperState.Ready) notice.cancel() else notice.show(state)
        },
        // Words and result codes only.
        log = { Log.i(TAG, it) },
    )

    /** Also brings back a notice that was swiped away. */
    fun begin() {
        setup.begin()
        refreshNotice()
    }

    fun refreshNotice() = notice.show(setup.state.value)

    override fun canNotify() = notice.canShow()

    override fun wifiDebugging() = Settings.Global.getInt(context.contentResolver, "adb_wifi_enabled", 0) == 1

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

    override fun start(port: Int, key: ByteArray, token: String): Int = own {
        val check = object : ShellCheck {
            override fun seen(nonce: String) = within(SEEN_MS) {
                Settings.Global.getString(context.contentResolver, CHECK_SETTING) == nonce
            }
        }
        adbStartHelper(port.toUShort(), adbCertificate(key), key, context.applicationInfo.sourceDir, token, check).toInt()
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
