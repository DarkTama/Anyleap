package dev.anyleap.companion.data

import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.File
import java.io.IOException
import java.security.GeneralSecurityException
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.interfaces.RSAPrivateCrtKey
import java.security.interfaces.RSAPublicKey
import java.security.spec.PKCS8EncodedKeySpec
import java.security.spec.RSAPublicKeySpec
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import uniffi.anyleap_proto.AdbException

/*
 * Set-up of the phone helper, its return and Turn off (SPEC-45 §4.1, §4.2, §5). Everything that
 * touches the phone is passed in. Nothing here logs the code, the token, the key or a network.
 */

enum class Step { Pairing, Finding, Starting, TurningOff, Returning }

enum class Reason {
    NotifyBlocked, NoPairingPort, NoConnectPort, WrongCode, NotPaired, NotAdbd, NotShell, HelperDidNotStart, Timeout, Io, NotTurnedOff, NotTurnedOffStillOn,
}

sealed interface HelperState {
    data object Unsupported : HelperState
    data object Off : HelperState
    data object WaitingForCode : HelperState
    data class Working(val step: Step) : HelperState
    /** Only what a good Ping said in this process, never what the files say. */
    data object Ready : HelperState
    /** [returning]: a return failed, not a set-up the user is doing. */
    data class Failed(val reason: Reason, val returning: Boolean = false) : HelperState
    /** Set up, not running, and why. */
    data class Held(val why: Hold) : HelperState
    /** Set up, not running, and nothing speaks against a return. */
    data object Stopped : HelperState
    /** Off, but Wireless debugging was turned on for a set-up that never got as far as a helper. */
    data object LeftOn : HelperState
}

fun helperText(state: HelperState): String = when (state) {
    HelperState.Unsupported -> "Control from a PC needs Android 11 or newer."
    HelperState.Off -> "Off."
    HelperState.LeftOn ->
        "Off. Wireless debugging is still on: AnyLeap cannot switch it off automatically. " +
            "Turn it off in Android settings, under Developer options."
    HelperState.Stopped -> "Not running."
    is HelperState.Held -> when (state.why) {
        Hold.NotSetUp -> "Not running: it is not set up."
        Hold.SwitchedOff -> "Not running. It does not start by itself."
        Hold.DeveloperOptionsOff -> "Not running: Developer options are off."
        Hold.UserTurnedOff -> "Not running: you turned Wireless debugging off."
        Hold.NoWifi -> "Not running: this phone is not on Wi-Fi."
        Hold.UnknownNetwork -> "Not running: it has not been used on this Wi-Fi yet. Android may ask."
        Hold.NoRight -> "Not running: AnyLeap may not turn Wireless debugging on. Turn it on."
        Hold.SetUpAgain -> "This phone no longer accepts the key. Set up again."
    }
    HelperState.WaitingForCode ->
        "Open Wireless debugging, then Pair device with pairing code. Keep it open and type the code into the notification."
    HelperState.Ready -> "Ready. A paired PC can ask to see this screen. To let one control this phone, turn on May control this phone on its page."
    is HelperState.Working -> when (state.step) {
        Step.Pairing -> "Pairing."
        Step.Finding -> "Looking for Wireless debugging."
        Step.Starting -> "Starting the helper."
        Step.TurningOff -> "Turning off."
        Step.Returning -> "Starting the helper again."
    }
    // A return is tried again with Start now, so it does not ask for a new pairing.
    is HelperState.Failed -> failureText(state.reason).let { if (state.returning) it.removeSuffix(" Pair again.") else it }
}

private fun failureText(reason: Reason): String = when (reason) {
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
        Reason.NotTurnedOffStillOn -> failureText(Reason.NotTurnedOff) +
            " It is still on: AnyLeap cannot switch it off automatically. " +
            "Turn it off in Android settings, under Developer options."
}

/**
 * Whether [state] belongs in the set-up's notification: what the user does by hand. A return says
 * nothing there, and what it finds is on the page.
 */
fun showsNotice(state: HelperState): Boolean = when (state) {
    HelperState.WaitingForCode -> true
    is HelperState.Working -> state.step != Step.Returning
    is HelperState.Failed -> !state.returning
    else -> false
}

/**
 * What is kept between runs. [port], [token] and [apk] are of a helper that was started, [known] the
 * networks our own connection to `adbd` worked on, the newest last. [keyUsedAtMs] is 0 until the key
 * was first used to start a helper.
 */
data class HelperRecord(
    val wifiWasOn: Boolean,
    val port: Int? = null,
    val token: ByteArray? = null,
    val apk: String? = null,
    val known: Set<String> = emptySet(),
    val startByItself: Boolean = true,
    val userTurnedOff: Boolean = false,
    val keyRefused: Boolean = false,
    val keyUsedAtMs: Long = 0,
)

private const val FORMAT = 2
private const val MAX_NETWORKS = 16

private fun Set<String>.withNewest(network: String?): Set<String> =
    if (network == null) this else (this - network + network).toList().takeLast(MAX_NETWORKS).toSet()

/** The `adb` key and the record, each sealed by [wrapper]. */
class HelperFiles(dir: File, private val wrapper: KeyWrapper) {
    private val keyFile = File(dir, "adb.key.sealed")
    private val recordFile = File(dir, "helper.sealed")

    @Synchronized
    fun key(generate: () -> ByteArray): ByteArray =
        read(keyFile) ?: generate().also { keyFile.writeAtomically(wrapper.wrap(it)) }

    /** The key if there is one: none is made. */
    @Synchronized
    fun existingKey(): ByteArray? = read(keyFile)

    /** Null also for a record that cannot be read: as if nothing was stored. */
    @Synchronized
    fun load(): HelperRecord? {
        val plain = read(recordFile) ?: return null
        val data = DataInputStream(ByteArrayInputStream(plain))
        return try {
            if (data.readByte().toInt() != FORMAT) return null
            HelperRecord(
                wifiWasOn = data.readBoolean(),
                port = data.readInt().takeIf { it != 0 },
                token = ByteArray(data.readUnsignedByte()).also { data.readFully(it) }.takeIf { it.isNotEmpty() },
                apk = data.readUTF().takeIf { it.isNotEmpty() },
                known = List(data.readUnsignedByte()) { data.readUTF() }.toSet(),
                startByItself = data.readBoolean(),
                userTurnedOff = data.readBoolean(),
                keyRefused = data.readBoolean(),
                keyUsedAtMs = data.readLong(),
            )
        } catch (e: IOException) {
            null
        }
    }

    @Synchronized
    fun save(record: HelperRecord) {
        val plain = ByteArrayOutputStream()
        DataOutputStream(plain).run {
            writeByte(FORMAT)
            writeBoolean(record.wifiWasOn)
            writeInt(record.port ?: 0)
            writeByte(record.token?.size ?: 0)
            record.token?.let { write(it) }
            writeUTF(record.apk.orEmpty())
            writeByte(record.known.size)
            record.known.forEach { writeUTF(it) }
            writeBoolean(record.startByItself)
            writeBoolean(record.userTurnedOff)
            writeBoolean(record.keyRefused)
            writeLong(record.keyUsedAtMs)
        }
        recordFile.writeAtomically(wrapper.wrap(plain.toByteArray()))
    }

    /** Changes the record if there is one: nothing comes back after [clear]. */
    @Synchronized
    fun update(change: (HelperRecord) -> HelperRecord) {
        load()?.let { save(change(it)) }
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

/** What the set-up and the return do on the phone. Every call may block. */
interface HelperPhone {
    fun canNotify(): Boolean
    fun wifiDebugging(): Boolean
    /** Whether the app holds the right to write secure settings. */
    fun rightHeld(): Boolean
    /** Read only: USB debugging is never written. */
    fun usbDebugging(): Boolean
    fun developerOptions(): Boolean
    fun wifi(): Boolean
    /** [networkId] of the Wi-Fi network; null when it cannot be told. */
    fun network(): String?
    /** The path of the installed package: another one after an update. */
    fun apk(): String
    /** Writes the setting and reads it back a moment later: false when it did not stick. */
    fun setWifiDebugging(on: Boolean): Boolean
    /** A port not in [tried] that somebody holds; null when the pairing dialog is not open. */
    fun pairingPort(tried: Set<Int>): Int?
    /** Gives up once [cancelled] says so. */
    fun connectPort(cancelled: () -> Boolean): Int?
    fun pair(port: Int, code: String, key: ByteArray)
    /** The port the started helper listens on. Takes at most [limitMs]. */
    fun start(port: Int, key: ByteArray, token: String, limitMs: Long): Int
    /** Uses the key once: connects and starts nothing. */
    fun refreshKey(port: Int, key: ByteArray)
    fun ask(port: Int, token: ByteArray, word: HelperWord): String?
}

private const val DONE = "exit=0"
/** A list may hold pairing ports of other apps beside the dialog's. */
private const val MAX_PAIRING_PORTS = 3
private val SIX_DIGITS = Regex("[0-9]{6}")
private const val START_LIMIT_MS = 20_000L
/** Of the whole of Turn off, when it has to start a helper to quit it. */
private const val TURN_OFF_MS = 25_000L
/** Kept back from [TURN_OFF_MS] for the start and the quit, and for the quit alone. */
private const val SEARCH_END_MS = 10_000L
private const val QUIT_MS = 3_000L
/** The least time a start is tried with. */
private const val LEAST_START_MS = 2_000L
/** How long a set-up the user began keeps the return away: the pairing dialog must not be disturbed. */
private const val BY_HAND_MS = 10 * 60_000L
private const val REFRESH_MS = 24 * 60 * 60_000L
/** What the user's tap on **Start now** does not wait for. */
private val ASKED_SKIPS = setOf(Hold.SwitchedOff, Hold.UserTurnedOff, Hold.UnknownNetwork)
/** What Turn off does not wait for: it never undoes the user's own switching off. */
private val TURN_OFF_SKIPS = setOf(Hold.SwitchedOff, Hold.UnknownNetwork)

/** How a write of Wireless debugging to 1 went: [Held] was not tried, [Refused] did not stick. */
private enum class Switched { On, Held, Refused }

/**
 * The calls block and may run on different threads. [turnOff] cancels a running [code] or [restart]
 * and waits for it to end, then quits the helper that one may have started.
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
    /** Monotonic, for durations. */
    private val clock: () -> Long = { System.nanoTime() / 1_000_000 },
    /** Wall clock: the last use of the key outlives a restart of the phone. */
    private val wall: () -> Long = System::currentTimeMillis,
    private val own: OwnAdb = OwnAdb(),
) {
    private val lock = Any()
    /** Held by the one set-up that runs, and by Turn off, which so waits for it. */
    private val work = Any()
    /** Counts what ends a running set-up or return: Turn off, and for a return a new set-up. */
    @Volatile
    private var turnedOff = 0
    /** Counts what ends a return or a daily use of the key: a set-up by hand, and Turn off. */
    @Volatile
    private var returnsEnded = 0
    /** Held around every write of Wireless debugging. */
    private val writing = Any()
    /** The visit under way. */
    @Volatile
    private var visiting: Visit? = null
    /** Counts the taps that switched **Start by itself** off: they end an unattended return. */
    @Volatile
    private var switchedOff = 0
    private val taps = AtomicLong()
    private var lastTap = 0L
    /** Whether somebody runs who returns the helper: without, the switch would do nothing. */
    @Volatile
    var listening = false
    private var returning = false
    /** When the user last did something of a set-up; null once it is done or given up. */
    private var byHandAt: Long? = null
    /** Off and on was tried since the network last arrived. */
    @Volatile
    private var toggled = false
    private var refreshTriedAt: Long? = null
    private val watch = WifiDebuggingWatch()
    private val current = MutableStateFlow<HelperState>(if (supported) HelperState.Off else HelperState.Unsupported)
    val state: StateFlow<HelperState> = current

    private val runs get() = enabled && supported
    private val idle get() = current.value.let { it !is HelperState.Working && it != HelperState.Ready }
    private val settingUp get() = current.value == HelperState.WaitingForCode || byHandAt?.let { clock() - it < BY_HAND_MS } == true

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
        fun settled() = current.value.let {
            it == HelperState.Off || it == HelperState.Ready || it == HelperState.LeftOn ||
                it is HelperState.Held || it == HelperState.Stopped || it is HelperState.Failed && it.returning
        }
        val before = synchronized(lock) {
            if (!settled()) return
            turnedOff
        }
        val record = load()
        val good = record?.let(::answers) == true
        // Said also where nothing returns the helper by itself: why it does not run, or that it does not.
        val down = record?.takeIf { !good && it.port != null }
            ?.let { stored ->
                val facts = facts(stored)
                // A switch that is not shown is not named either.
                val why = Hold.entries.firstOrNull { (listening || it != Hold.SwitchedOff) && holds(it, facts) }
                why?.let { HelperState.Held(it) } ?: HelperState.Stopped
            }
        val stillOn = current.value == HelperState.LeftOn && phone.wifiDebugging()
        synchronized(lock) {
            if (before != turnedOff || !settled()) return
            if (current.value == HelperState.LeftOn && !stillOn) set(HelperState.Off)
            when {
                good -> set(HelperState.Ready)
                down != null && current.value !is HelperState.Failed -> set(down)
                current.value == HelperState.Ready -> set(HelperState.Off)
                else -> Unit
            }
        }
    }

    /** Where the helper of this package was started and what signs in there; null: none is known. */
    fun running(): Pair<Int, ByteArray>? {
        val record = load()?.takeIf { it.apk == phone.apk() } ?: return null
        return (record.port ?: return null) to (record.token ?: return null)
    }

    /** Whether the stored helper is of this package and answers. */
    private fun answers(record: HelperRecord): Boolean =
        record.port != null && record.token != null && record.apk == phone.apk() &&
            phone.ask(record.port, record.token, HelperWord.Ping) == "PONG"

    /** The user agreed: from now on the code is waited for. */
    fun begin() {
        if (!runs) return
        synchronized(lock) {
            if (!supersede()) return
            if (!phone.canNotify()) return set(HelperState.Failed(Reason.NotifyBlocked))
            byHandAt = clock()
            try {
                // Recorded once: a second try must not take the user's own switching as the state before.
                // A set-up that was left before any helper started says nothing about today.
                val old = load()
                if (old == null || old.port == null && current.value == HelperState.Off) {
                    val found = phone.wifiDebugging()
                    files.save(old?.copy(wifiWasOn = found) ?: HelperRecord(found))
                }
            } catch (e: Exception) {
                return set(HelperState.Failed(Reason.Io))
            }
            set(HelperState.WaitingForCode)
        }
        // At the tap, while the user is still on this page: a visit puts nothing back later.
        visiting?.release(restore = true)
    }

    /** The code from the notification: pair, start the helper, sign in. */
    fun code(text: String) {
        if (!runs) return
        val digits = text.filterNot { it.isWhitespace() }
        val run: Int
        val record: HelperRecord
        synchronized(lock) {
            if (!supersede()) return
            byHandAt = clock()
            // Without a record nothing waits for a code: late, or after Turn off.
            record = load() ?: return
            if (!SIX_DIGITS.matches(digits)) return set(HelperState.Failed(Reason.WrongCode))
            run = turnedOff
            set(HelperState.Working(Step.Pairing))
        }
        // The user is at the pairing dialog: nothing is written under it.
        visiting?.release(restore = false)
        synchronized(work) {
            try {
                setUp(run, digits)
            } catch (e: AdbException) {
                finish(run, HelperState.Failed(reason(e)))
            } catch (e: Exception) {
                log("set-up failed: ${e.javaClass.simpleName}")
                finish(run, HelperState.Failed(Reason.Io))
            }
        }
    }

    /**
     * A set-up by hand ends a return or a daily use of the key, wherever it is. False when the set-up
     * itself is not to be taken now. Under [lock].
     */
    private fun supersede(): Boolean {
        if (current.value == HelperState.Working(Step.Returning)) set(HelperState.Off)
        if (!idle) return false
        returnsEnded++
        return true
    }

    private fun setUp(run: Int, code: String) {
        fun fail(reason: Reason) {
            finish(run, HelperState.Failed(reason))
        }
        val key = pair(run, code) ?: return
        if (!finish(run, HelperState.Working(Step.Finding))) return
        val connect = phone.connectPort { run != turnedOff } ?: return fail(Reason.NoConnectPort)
        if (!finish(run, HelperState.Working(Step.Starting))) return
        startStored(connect, key, START_LIMIT_MS)
        files.update { it.copy(startByItself = true, userTurnedOff = false) }
        val (helper, token) = files.load()!!.let { it.port!! to it.token!! }
        if (run != turnedOff) return
        if (phone.ask(helper, token, HelperWord.Ping) != "PONG") return fail(Reason.HelperDidNotStart)
        // The right is for the helper's return (§4.2); without it the helper works all the same.
        log("grant ${phone.ask(helper, token, HelperWord.Grant)}")
        synchronized(lock) { if (run == turnedOff) byHandAt = null }
        finish(run, HelperState.Ready)
    }

    /**
     * Starts a helper and stores it. Stored after a Turn off too: that one waits for this run and
     * quits what is stored.
     */
    private fun startStored(connect: Int, key: ByteArray, limitMs: Long) {
        val network = phone.network()
        // Before the start: from here on a helper may run, also when no answer says so.
        files.update { it.copy(keyUsedAtMs = wall()) }
        val token = randomBytes()
        val helper = phone.start(connect, key, token.toHex(), limitMs)
        files.update {
            it.copy(
                port = helper, token = token, apk = phone.apk(), known = it.known.withNewest(network),
                keyRefused = false,
            )
        }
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

    private fun facts(record: HelperRecord) = ReturnFacts(
        record = record.port != null, rightHeld = phone.rightHeld(), startByItself = record.startByItself,
        developerOptions = phone.developerOptions(), userTurnedOff = record.userTurnedOff, wifi = phone.wifi(),
        wifiDebugging = phone.wifiDebugging(), network = phone.network(), known = record.known,
        pairedKeyRefused = record.keyRefused,
    )

    /**
     * Why Wireless debugging may not be written to 1 now; null when it may. Everything is read anew.
     * [skips]: what the user's own tap does not wait for.
     */
    private fun against(skips: Set<Hold>): Hold? {
        val record = load() ?: return Hold.NotSetUp
        // A switching off that is not judged yet is the user's until shown otherwise.
        if (watch.pending && Hold.UserTurnedOff !in skips) return Hold.UserTurnedOff
        val facts = facts(record).copy(record = true, wifiDebugging = false)
        return Hold.entries.firstOrNull { it !in skips && holds(it, facts) }
    }

    /** Android did not keep our 1: on this network it is not tried again. */
    private fun refused(network: String?): HelperState {
        if (!phone.wifi()) return HelperState.Held(Hold.NoWifi)
        if (network != null && phone.network() == network) files.update { it.copy(known = it.known - network) }
        return HelperState.Held(Hold.UnknownNetwork)
    }

    /**
     * One visit at `adbd` with the Companion's own key: Wireless debugging is on for it, and is put
     * back as it was found. Claimed as the Companion's own from the first write to the last. The only
     * place that writes the setting; [run] is [returnsEnded] of whoever asks. [sawOn]: the setting
     * when the caller decided to come; on then and off now is somebody's switching, and stays.
     */
    private inner class Visit(private val run: Int, private val skips: Set<Hold>, private val sawOn: Boolean) {
        private val found = phone.wifiDebugging()
        private val foundOn = phone.network()
        /** The value we last wrote; null while we wrote nothing. */
        private var wrote: Boolean? = null
        /** A set-up took over: from then on nothing is written. */
        private var released = false
        /** A helper runs that Wireless debugging going off would end without USB debugging. */
        var helperRuns = false
        /** The quit word was taken: that helper writes the setting itself. */
        var handedOver = false

        private val over get() = released || run != returnsEnded

        fun on(): Switched = synchronized(writing) {
            when {
                phone.wifiDebugging() -> Switched.On
                sawOn -> Switched.Held
                else -> raise()
            }
        }

        /** Every write of 1, but for [putBack]: of what we ourselves switched off. Under [writing]. */
        private fun raise(): Switched {
            if (over || against(skips) != null) return Switched.Held
            own.turnedOn()
            return if (write(true)) Switched.On else Switched.Refused
        }

        /** Off and on again, for an `adbd` that does not run although the setting reads on; null when not tried. */
        fun offAndOn(): Switched? {
            synchronized(writing) {
                // Off by now means somebody switched it off: that stays, and stays theirs.
                if (over || !phone.wifiDebugging() || against(skips) != null) return null
                own.turnedOn()
                if (!write(false)) return null
            }
            // Not held in between: whoever ends this visit comes in here.
            return synchronized(writing) {
                if (over) {
                    Switched.Held
                } else {
                    raise().also { if (it == Switched.Refused) wrote = null } // not to be put back
                }
            }
        }

        private fun write(on: Boolean): Boolean {
            // A write that changes nothing has no change to call ours.
            if (phone.wifiDebugging() == on) return true
            watch.ours(on, clock())
            val stuck = phone.setWifiDebugging(on)
            if (stuck) wrote = on else watch.forget()
            return stuck
        }

        private fun putBack() {
            val ours = wrote ?: return
            if (ours == found) return
            // Our own off of a setting that was on: back only where it was on.
            if (found && (!phone.rightHeld() || phone.network() != foundOn)) return
            write(found)
        }

        fun release(restore: Boolean) {
            synchronized(writing) {
                if (!released && restore) putBack()
                released = true
            }
        }

        fun end() {
            synchronized(writing) {
                val keep = !found && helperRuns && !phone.usbDebugging()
                if (!released && !handedOver && !keep) putBack()
            }
        }
    }

    private fun <T> visit(run: Int, skips: Set<Hold>, sawOn: Boolean, block: (Visit) -> T): T = own.during(clock) {
        val visit = Visit(run, skips, sawOn)
        visiting = visit
        try {
            block(visit)
        } finally {
            visit.end()
            visiting = null
        }
    }

    /**
     * Brings the helper back (§4.2), or says why not; true when it is Ready. [asked]: the user tapped
     * **Start now**. Unattended it does nothing while a set-up by hand or a change of the setting is
     * not decided yet.
     */
    fun restart(asked: Boolean): Boolean {
        if (!runs) return false
        val run: Int
        synchronized(lock) {
            if (returning || current.value is HelperState.Working || current.value == HelperState.WaitingForCode) return false
            if (!asked && (settingUp || watch.pending)) return false
            returning = true
            run = returnsEnded
        }
        return try {
            synchronized(work) { run == returnsEnded && back(run, asked) }
        } catch (e: AdbException) {
            if (e is AdbException.NotPaired) {
                files.update { it.copy(keyRefused = true) }
                finishReturn(run, HelperState.Held(Hold.SetUpAgain))
            } else {
                finishReturn(run, HelperState.Failed(reason(e), returning = true))
            }
            false
        } catch (e: Exception) {
            log("return failed: ${e.javaClass.simpleName}")
            finishReturn(run, HelperState.Failed(Reason.Io, returning = true))
            false
        } finally {
            synchronized(lock) { returning = false }
        }
    }

    /** [finish] for a return. */
    private fun finishReturn(run: Int, new: HelperState): Boolean = synchronized(lock) {
        (run == returnsEnded).also { if (it) set(new) }
    }

    private fun back(run: Int, asked: Boolean): Boolean {
        val switches = switchedOff
        val before = load() ?: return false
        if (before.port == null || before.token == null) return false
        fun ready(): Boolean = finishReturn(run, HelperState.Ready).also {
            // Only a tap that got there takes back an earlier switching off.
            if (it && asked) files.update { record -> record.copy(userTurnedOff = false) }
        }
        if (answers(before)) return ready()
        if (run != returnsEnded) return false
        // The Ping can take long: the switch or the user's hand may have changed meanwhile.
        val record = load() ?: return false
        val skips = if (asked) ASKED_SKIPS else emptySet()
        val facts = facts(record)
        val hold = Hold.entries.firstOrNull { it !in skips && holds(it, facts) }
        val key = files.existingKey()
        if (hold != null || key == null) {
            finishReturn(run, HelperState.Held(hold ?: Hold.SetUpAgain))
            return false
        }
        if (!finishReturn(run, HelperState.Working(Step.Returning))) return false
        val over = { run != returnsEnded || !asked && switches != switchedOff }
        val end = visit(run, skips, facts.wifiDebugging) { visit -> reach(run, skips, over, visit, key) }
        // Said after the setting is back. Without an end and not superseded, the switch ended it.
        if (end == HelperState.Ready) return ready()
        finishReturn(run, end ?: HelperState.Held(Hold.SwitchedOff))
        return false
    }

    /** The state the return ends in; null when it was ended. */
    private fun reach(run: Int, skips: Set<Hold>, over: () -> Boolean, visit: Visit, key: ByteArray): HelperState? {
        fun failed(reason: Reason) = HelperState.Failed(reason, returning = true)
        fun held() = if (over()) null else HelperState.Held(against(skips) ?: Hold.UserTurnedOff)
        if (over()) return null
        val network = phone.network()
        when (visit.on()) {
            Switched.Refused -> return refused(network)
            Switched.Held -> return held()
            Switched.On -> Unit
        }
        if (over()) return null
        var port = phone.connectPort(over)
        if (port == null && !over() && !toggled && phone.rightHeld()) {
            val again = visit.offAndOn()
            if (again != null) {
                toggled = true
                when (again) {
                    Switched.Refused -> return refused(network)
                    Switched.Held -> return held()
                    Switched.On -> port = phone.connectPort(over)
                }
            }
        }
        if (over()) return null
        startStored(port ?: return failed(Reason.NoConnectPort), key, START_LIMIT_MS)
        // Ended during the start: the setting goes back, and the stored helper is for who ended it.
        if (run != returnsEnded) return null
        visit.helperRuns = true
        val record = load() ?: return null
        if (!answers(record)) {
            visit.helperRuns = false
            return failed(Reason.HelperDidNotStart)
        }
        if (!phone.rightHeld()) log("grant ${phone.ask(record.port!!, record.token!!, HelperWord.Grant)}")
        return HelperState.Ready
    }

    /**
     * Once a day, so that `adbd` does not forget the key while the helper runs for weeks: a visit
     * that starts nothing, where Wireless debugging is on or a return could turn it on.
     */
    fun refreshKey() {
        if (!runs) return
        val run: Int
        synchronized(lock) {
            if (returning || current.value is HelperState.Working || settingUp || watch.pending) return
            run = returnsEnded
        }
        synchronized(work) {
            val record = load() ?: return
            val now = wall()
            // A last use in the future is a wrong clock: due.
            if (run != returnsEnded || now - record.keyUsedAtMs in 0 until REFRESH_MS) return
            if (refreshTriedAt?.let { clock() - it < REFRESH_MS } == true) return
            val facts = facts(record)
            val may = if (facts.wifiDebugging) {
                facts.record && facts.wifi && facts.developerOptions && !facts.pairedKeyRefused
            } else {
                holdOf(facts) == null
            }
            val key = files.existingKey()
            if (!may || key == null) return
            refreshTriedAt = clock()
            try {
                visit(run, emptySet(), facts.wifiDebugging) { visit ->
                    visit.helperRuns = current.value == HelperState.Ready
                    val network = phone.network()
                    when (visit.on()) {
                        Switched.Refused -> refused(network)
                        Switched.Held -> Unit
                        Switched.On -> {
                            val port = phone.connectPort { run != returnsEnded }
                            if (port != null && run == returnsEnded) {
                                phone.refreshKey(port, key)
                                files.update { it.copy(keyUsedAtMs = now, known = it.known.withNewest(network)) }
                            }
                        }
                    }
                }
            } catch (e: AdbException.NotPaired) {
                files.update { it.copy(keyRefused = true) }
                if (current.value != HelperState.Ready) finishReturn(run, HelperState.Held(Hold.SetUpAgain))
            } catch (e: Exception) {
                log("key use failed: ${e.javaClass.simpleName}")
            }
        }
    }

    /**
     * From the observer of the Wireless debugging setting; [judge] follows [VERDICT_MS] later.
     * False for the Companion's own write.
     */
    fun wifiDebuggingChanged(): Boolean = runs && watch.changed(phone.wifiDebugging(), phone.network(), clock())

    fun wifiLost() = watch.lost()

    /** A network arrived: off and on may be tried once again. */
    fun networkArrived() {
        toggled = false
    }

    fun judge() {
        if (!runs) return
        val network = phone.network()
        when (watch.verdict(network, clock())) {
            Verdict.UserTurnedOff -> files.update { it.copy(userTurnedOff = true) }
            Verdict.UserTurnedOn -> files.update { it.copy(userTurnedOff = false) }
            Verdict.NetworkRefused -> files.update { it.copy(known = it.known - network!!) }
            null -> Unit
        }
    }

    /** The switch **Start by itself** as stored; null while no helper was started. */
    fun startByItself(): Boolean? = load()?.takeIf { it.port != null }?.startByItself

    /** What the page shows of it: nothing while nobody listens to it. */
    fun startSwitch(): Boolean? = startByItself().takeIf { listening }

    /** The number of a tap on the switch, taken on the thread of the taps. */
    fun tapped(): Long = taps.incrementAndGet()

    /** [tap]: an older tap that is stored late changes nothing. */
    fun setStartByItself(on: Boolean, tap: Long = tapped()) {
        if (!enabled) return
        synchronized(taps) {
            if (tap < lastTap) return
            lastTap = tap
            files.update { it.copy(startByItself = on) }
            if (!on) switchedOff++
        }
    }

    fun turnOff() {
        if (!runs) return
        synchronized(lock) {
            if (current.value == HelperState.Working(Step.TurningOff)) return
            turnedOff++
            returnsEnded++
            byHandAt = null
            // Said at once; what follows may have to wait for a running set-up.
            set(HelperState.Working(Step.TurningOff))
        }
        synchronized(work) {
            val end = try {
                quit()
            } catch (e: Exception) {
                log("turn off failed: ${e.javaClass.simpleName}")
                HelperState.Failed(Reason.NotTurnedOff)
            }
            synchronized(lock) { set(end) }
        }
    }

    /** Off when nothing of the helper's is left behind. */
    private fun quit(): HelperState {
        val end = clock() + TURN_OFF_MS
        val record = load()
        // Only a helper takes the right back and writes Wireless Debugging. It is not switched on
        // where the user has switched it off since the set-up.
        val on = record?.wifiWasOn == true && !record.userTurnedOff && !watch.pending
        val word = if (on) HelperWord.QuitWifiOn else HelperWord.QuitWifiOff
        var done = record?.port != null && record.token != null && askToQuit(record.port, record.token, word)
        // No answer from the stored one, or a start that was never confirmed: a new helper ends the
        // older ones, and takes the quit word.
        val used = record != null && (record.port != null || record.keyUsedAtMs != 0L)
        if (!done && used) done = runCatching { startAndQuit(record!!, word, end) }.getOrDefault(false)
        // Without a start there is nothing but the right to look for.
        if (!done && !used) done = !phone.rightHeld()
        files.clear()
        val leftOn = record != null && !record.wifiWasOn && phone.wifiDebugging()
        return when {
            !done -> HelperState.Failed(if (leftOn) Reason.NotTurnedOffStillOn else Reason.NotTurnedOff)
            // No helper ever ran, so nothing may write the setting the user turned on.
            leftOn && !used -> HelperState.LeftOn
            else -> HelperState.Off
        }
    }

    /** The helper writes the setting after its answer: that write is ours too. */
    private fun askToQuit(port: Int, token: ByteArray, word: HelperWord): Boolean {
        val on = word == HelperWord.QuitWifiOn
        val changes = phone.wifiDebugging() != on
        if (changes) watch.ours(on, clock())
        return (phone.ask(port, token, word) == DONE).also { if (!it && changes) watch.forget() }
    }

    /** By the rules of a return the user asked for, within [TURN_OFF_MS]. */
    private fun startAndQuit(record: HelperRecord, word: HelperWord, end: Long): Boolean {
        val facts = facts(record).copy(record = true)
        if (Hold.entries.any { holds(it, facts) && it !in ASKED_SKIPS }) return false
        val key = files.existingKey() ?: return false
        return visit(returnsEnded, TURN_OFF_SKIPS, facts.wifiDebugging) { visit ->
            if (visit.on() != Switched.On) return@visit false
            val late = { clock() >= end - SEARCH_END_MS }
            var port = phone.connectPort(late)
            if (port == null && !late() && phone.rightHeld() && visit.offAndOn() == Switched.On) {
                port = phone.connectPort(late)
            }
            val limit = minOf(START_LIMIT_MS, end - clock() - QUIT_MS)
            if (port == null || limit < LEAST_START_MS) return@visit false
            val token = randomBytes()
            val helper = phone.start(port, key, token.toHex(), limit)
            askToQuit(helper, token, word).also { visit.handedOver = it }
        }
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
