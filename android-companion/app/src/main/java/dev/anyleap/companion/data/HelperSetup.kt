package dev.anyleap.companion.data

import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.File
import java.security.GeneralSecurityException
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.interfaces.RSAPrivateCrtKey
import java.security.interfaces.RSAPublicKey
import java.security.spec.PKCS8EncodedKeySpec
import java.security.spec.RSAPublicKeySpec
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import uniffi.anyleap_proto.AdbException

/*
 * Set-up of the phone helper and Turn off (SPEC-45 §4.1, §5). Everything that touches the phone is
 * passed in. Nothing here logs the code, the token or the key.
 */

enum class Step { Pairing, Finding, Starting, TurningOff }

enum class Reason {
    NotifyBlocked, NoPairingPort, NoConnectPort, WrongCode, NotPaired, NotAdbd, NotShell, HelperDidNotStart, Timeout, Io, NotTurnedOff,
}

sealed interface HelperState {
    data object Unsupported : HelperState
    data object Off : HelperState
    data object WaitingForCode : HelperState
    data class Working(val step: Step) : HelperState
    /** Only what a good Ping said in this process, never what the files say. */
    data object Ready : HelperState
    data class Failed(val reason: Reason) : HelperState
}

fun helperText(state: HelperState): String = when (state) {
    HelperState.Unsupported -> "Control from a PC needs Android 11 or newer."
    HelperState.Off -> "Off."
    HelperState.WaitingForCode ->
        "Open Wireless debugging, then Pair device with pairing code. Keep it open and type the code into the notification."
    HelperState.Ready ->
        "Ready. The helper is running. It cannot show or control this phone yet, and it stops after an hour " +
            "unused and when the phone restarts."
    is HelperState.Working -> when (state.step) {
        Step.Pairing -> "Pairing."
        Step.Finding -> "Looking for Wireless debugging."
        Step.Starting -> "Starting the helper."
        Step.TurningOff -> "Turning off."
    }
    is HelperState.Failed -> when (state.reason) {
        Reason.NotifyBlocked -> "Allow notifications for AnyLeap: the code is typed into one."
        Reason.NoPairingPort -> "No pairing dialog found. Open Pair device with pairing code and keep it open."
        Reason.NoConnectPort -> "Wireless debugging was not found. Check that it is on."
        Reason.WrongCode -> "That code did not work. Type the six digits shown now."
        Reason.NotPaired -> "This phone does not accept the key. Pair again."
        Reason.NotAdbd -> "What answered is not Android's debugging service. Pair again."
        Reason.NotShell -> "The connection does not have the rights of a debugger. Nothing was started."
        Reason.HelperDidNotStart -> "The helper did not start."
        Reason.Timeout -> "Android did not answer in time. Try again."
        Reason.Io -> "Something went wrong on this phone. Try again."
        Reason.NotTurnedOff ->
            "Not turned off completely: the helper did not answer. To take its right back on this phone, " +
                "set up again, then tap Turn off. From a computer: adb shell pm revoke dev.anyleap.companion android.permission.WRITE_SECURE_SETTINGS. " +
                "Uninstalling AnyLeap does the same. Check Wireless debugging in Developer options."
    }
}

/** What is kept between runs. [port] and [token] are of a helper that was started. */
class HelperRecord(val wifiWasOn: Boolean, val port: Int? = null, val token: ByteArray? = null)

/** The `adb` key and the record, each sealed by [wrapper]. */
class HelperFiles(dir: File, private val wrapper: KeyWrapper) {
    private val keyFile = File(dir, "adb.key.sealed")
    private val recordFile = File(dir, "helper.sealed")

    @Synchronized
    fun key(generate: () -> ByteArray): ByteArray =
        read(keyFile) ?: generate().also { keyFile.writeAtomically(wrapper.wrap(it)) }

    @Synchronized
    fun load(): HelperRecord? {
        val plain = read(recordFile) ?: return null
        val data = DataInputStream(ByteArrayInputStream(plain))
        val wifiWasOn = data.readBoolean()
        val port = data.readInt().takeIf { it != 0 }
        return HelperRecord(wifiWasOn, port, data.readBytes().takeIf { it.isNotEmpty() })
    }

    @Synchronized
    fun save(record: HelperRecord) {
        val plain = ByteArrayOutputStream()
        DataOutputStream(plain).run {
            writeBoolean(record.wifiWasOn)
            writeInt(record.port ?: 0)
            record.token?.let { write(it) }
        }
        recordFile.writeAtomically(wrapper.wrap(plain.toByteArray()))
    }

    @Synchronized
    fun clear() {
        for (file in listOf(keyFile, recordFile)) {
            file.delete()
            File(file.parentFile, "${file.name}.tmp").delete()
        }
    }

    private fun read(file: File): ByteArray? = if (!file.exists()) {
        null
    } else {
        try {
            wrapper.unwrap(file.readBytes())
        } catch (e: GeneralSecurityException) {
            null // the sealing key is gone or does not fit any more: as if nothing was stored
        } catch (e: IllegalArgumentException) {
            null // a file cut short
        }
    }
}

/** A new RSA 2048 key, PKCS#8. */
fun newAdbKey(): ByteArray =
    KeyPairGenerator.getInstance("RSA").apply { initialize(2048) }.generateKeyPair().private.encoded

/** The public half of [pkcs8] as `adbd` stores it. */
fun adbPublicKeyOf(pkcs8: ByteArray): String {
    val factory = KeyFactory.getInstance("RSA")
    val private = factory.generatePrivate(PKCS8EncodedKeySpec(pkcs8)) as RSAPrivateCrtKey
    val public = factory.generatePublic(RSAPublicKeySpec(private.modulus, private.publicExponent))
    return adbPublicKey(public as RSAPublicKey)
}

/** What the set-up does on the phone. Every call may block. */
interface HelperPhone {
    fun canNotify(): Boolean
    fun wifiDebugging(): Boolean
    /** Whether the app holds the right to write secure settings. */
    fun rightHeld(): Boolean
    /** A port not in [tried] that somebody holds; null when the pairing dialog is not open. */
    fun pairingPort(tried: Set<Int>): Int?
    /** Gives up once [cancelled] says so. */
    fun connectPort(cancelled: () -> Boolean): Int?
    fun pair(port: Int, code: String, key: ByteArray)
    /** The port the started helper listens on. */
    fun start(port: Int, key: ByteArray, token: String): Int
    fun ask(port: Int, token: ByteArray, word: HelperWord): String?
}

private const val DONE = "exit=0"
/** A list may hold pairing ports of other apps beside the dialog's. */
private const val MAX_PAIRING_PORTS = 3
private val SIX_DIGITS = Regex("[0-9]{6}")

/**
 * The calls block and may run on different threads. [turnOff] cancels a running [code] and waits
 * for it to end, then quits the helper that one may have started.
 *
 * [enabled] is the build flag: without it nothing here does anything.
 */
class HelperSetup(
    private val enabled: Boolean,
    private val supported: Boolean,
    private val files: HelperFiles,
    private val phone: HelperPhone,
    private val newKey: () -> ByteArray,
    private val onState: (HelperState) -> Unit = {},
    private val log: (String) -> Unit = {},
) {
    private val lock = Any()
    /** Held by the one set-up that runs, and by Turn off, which so waits for it. */
    private val work = Any()
    /** Counts the Turn offs. */
    @Volatile
    private var turnedOff = 0
    private val current = MutableStateFlow<HelperState>(if (supported) HelperState.Off else HelperState.Unsupported)
    val state: StateFlow<HelperState> = current

    private val runs get() = enabled && supported
    private val idle get() = current.value.let { it !is HelperState.Working && it != HelperState.Ready }

    private fun set(new: HelperState) {
        if (current.value == new) return
        current.value = new
        onState(new)
    }

    private fun load(): HelperRecord? = runCatching { files.load() }.getOrNull()

    /** Whether a key, a record or the right of an earlier set-up is still here. */
    fun leftover(): Boolean = enabled && (load() != null || phone.rightHeld())

    /** Asks the helper anew: at the start of the app, and whenever the state is shown. */
    fun check() {
        if (!runs) return
        val before = synchronized(lock) {
            if (current.value != HelperState.Off && current.value != HelperState.Ready) return
            turnedOff
        }
        val record = load()
        val good = record?.port != null && record.token != null &&
            phone.ask(record.port, record.token, HelperWord.Ping) == "PONG"
        synchronized(lock) {
            if (before == turnedOff && (current.value == HelperState.Off || current.value == HelperState.Ready)) {
                set(if (good) HelperState.Ready else HelperState.Off)
            }
        }
    }

    /** The user agreed: from now on the code is waited for. */
    fun begin() {
        if (!runs) return
        synchronized(lock) {
            if (!idle) return
            if (!phone.canNotify()) return set(HelperState.Failed(Reason.NotifyBlocked))
            try {
                // Recorded once: a second try must not take the user's own switching as the state before.
                // A set-up that was left before any helper started says nothing about today.
                val old = load()
                if (old == null || old.port == null && current.value == HelperState.Off) {
                    files.save(HelperRecord(phone.wifiDebugging()))
                }
            } catch (e: Exception) {
                return set(HelperState.Failed(Reason.Io))
            }
            set(HelperState.WaitingForCode)
        }
    }

    /** The code from the notification: pair, start the helper, sign in. */
    fun code(text: String) {
        if (!runs) return
        val digits = text.filterNot { it.isWhitespace() }
        val run: Int
        val record: HelperRecord
        synchronized(lock) {
            if (!idle) return
            // Without a record nothing waits for a code: late, or after Turn off.
            record = load() ?: return
            if (!SIX_DIGITS.matches(digits)) return set(HelperState.Failed(Reason.WrongCode))
            run = turnedOff
            set(HelperState.Working(Step.Pairing))
        }
        synchronized(work) {
            try {
                setUp(run, record.wifiWasOn, digits)
            } catch (e: AdbException) {
                finish(run, HelperState.Failed(reason(e)))
            } catch (e: Exception) {
                log("set-up failed: ${e.javaClass.simpleName}")
                finish(run, HelperState.Failed(Reason.Io))
            }
        }
    }

    private fun setUp(run: Int, wifiWasOn: Boolean, code: String) {
        fun fail(reason: Reason) {
            finish(run, HelperState.Failed(reason))
        }
        val key = pair(run, code) ?: return
        if (!finish(run, HelperState.Working(Step.Finding))) return
        val connect = phone.connectPort { run != turnedOff } ?: return fail(Reason.NoConnectPort)
        if (!finish(run, HelperState.Working(Step.Starting))) return
        val token = randomBytes()
        val helper = phone.start(connect, key, token.toHex())
        // Stored after a Turn off too: that one waits for this run and quits what is stored.
        synchronized(lock) { files.save(HelperRecord(wifiWasOn, helper, token)) }
        if (run != turnedOff) return
        if (phone.ask(helper, token, HelperWord.Ping) != "PONG") return fail(Reason.HelperDidNotStart)
        // The right is for the helper's return (§4.2); without it the helper works all the same.
        log("grant ${phone.ask(helper, token, HelperWord.Grant)}")
        finish(run, HelperState.Ready)
    }

    /**
     * Pairs at one of the listed ports and returns the key; null when a Turn off came in between or
     * no dialog is open. Throws the failure to tell: a wrong code before any other.
     */
    private fun pair(run: Int, code: String): ByteArray? {
        val tried = mutableSetOf<Int>()
        var failure: AdbException? = null
        while (tried.size < MAX_PAIRING_PORTS && run == turnedOff) {
            val port = phone.pairingPort(tried) ?: break
            tried.add(port)
            // Under the lock: no key is written after a Turn off.
            val key = synchronized(lock) { if (run == turnedOff) files.key(newKey) else null } ?: return null
            try {
                phone.pair(port, code, key)
                return key
            } catch (e: AdbException) {
                if (failure !is AdbException.WrongCode) failure = e
            }
        }
        failure?.let { throw it }
        finish(run, HelperState.Failed(Reason.NoPairingPort))
        return null
    }

    /** Sets [new] unless a Turn off came in between. */
    private fun finish(run: Int, new: HelperState): Boolean = synchronized(lock) {
        (run == turnedOff).also { if (it) set(new) }
    }

    fun turnOff() {
        if (!runs) return
        synchronized(lock) {
            if (current.value == HelperState.Working(Step.TurningOff)) return
            turnedOff++
            // Said at once; what follows may have to wait for a running set-up.
            set(HelperState.Working(Step.TurningOff))
        }
        synchronized(work) {
            val done = try {
                quit()
            } catch (e: Exception) {
                log("turn off failed: ${e.javaClass.simpleName}")
                false
            }
            synchronized(lock) { set(if (done) HelperState.Off else HelperState.Failed(Reason.NotTurnedOff)) }
        }
    }

    /** Whether nothing of the helper's is left behind. */
    private fun quit(): Boolean {
        val record = load()
        // Only the helper takes the right back and writes Wireless Debugging.
        val done = if (record?.port != null && record.token != null) {
            val word = if (record.wifiWasOn) HelperWord.QuitWifiOn else HelperWord.QuitWifiOff
            phone.ask(record.port, record.token, word) == DONE
        } else {
            !phone.rightHeld()
        }
        files.clear()
        return done
    }

    private fun reason(e: AdbException) = when (e) {
        is AdbException.NotAdbd -> Reason.NotAdbd
        is AdbException.WrongCode -> Reason.WrongCode
        is AdbException.NotPaired -> Reason.NotPaired
        is AdbException.NotShell -> Reason.NotShell
        is AdbException.HelperDidNotStart -> Reason.HelperDidNotStart
        is AdbException.Timeout -> Reason.Timeout
        is AdbException.Io -> Reason.Io
    }
}
