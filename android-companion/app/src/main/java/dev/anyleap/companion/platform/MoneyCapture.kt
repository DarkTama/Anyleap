package dev.anyleap.companion.platform

import android.service.notification.StatusBarNotification
import dev.anyleap.companion.data.MoneyState
import dev.anyleap.companion.data.MoneyStore
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.async
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import uniffi.anyleap_proto.ActionResult
import uniffi.anyleap_proto.MoneyBatch
import uniffi.anyleap_proto.MoneyBook
import uniffi.anyleap_proto.MoneyConfigWire
import uniffi.anyleap_proto.MoneyFilter
import uniffi.anyleap_proto.MoneyPeriod
import uniffi.anyleap_proto.MoneyRecord
import uniffi.anyleap_proto.MoneyRow
import uniffi.anyleap_proto.MoneySummary
import uniffi.anyleap_proto.MoneyException
import uniffi.anyleap_proto.MoneyNoticeWire
import uniffi.anyleap_proto.MoneyOp
import uniffi.anyleap_proto.MoneySourceConfig
import uniffi.anyleap_proto.NotifInput
import uniffi.anyleap_proto.NotifWire
import uniffi.anyleap_proto.notifFromInput

/** The part of the Rust `MoneyBook` that the service uses, so it can be tried without the native library. */
interface MoneyLedger {
    fun ingest(notices: List<MoneyNoticeWire>, nowUnix: Long): Boolean
    fun toBytes(): ByteArray
    fun since(epoch: String?, seq: ULong): MoneyBatch
    fun correct(op: MoneyOp, nowUnix: Long): Boolean
    fun categories(): List<String>
    fun addOlder(records: List<MoneyRecord>, nowUnix: Long): Boolean
    fun config(): MoneyConfigWire
    fun setSources(pkg: String, sources: List<MoneySourceConfig>): Boolean
    fun setConfig(cfg: MoneyConfigWire): Boolean
    fun summary(period: MoneyPeriod, currency: String?, nowMs: Long, utcOffsetMin: Int): MoneySummary
    fun rows(filter: MoneyFilter, offset: UInt, limit: UInt): List<MoneyRow>
}

class BookLedger(val book: MoneyBook) : MoneyLedger {
    override fun ingest(notices: List<MoneyNoticeWire>, nowUnix: Long) = book.ingest(notices, nowUnix)
    override fun toBytes() = book.toBytes()
    override fun since(epoch: String?, seq: ULong) = book.since(epoch, seq)
    override fun correct(op: MoneyOp, nowUnix: Long) = book.correct(op, nowUnix)
    override fun categories() = book.categories()
    override fun addOlder(records: List<MoneyRecord>, nowUnix: Long) = book.addOlder(records, nowUnix)
    override fun config() = book.config()
    override fun setSources(pkg: String, sources: List<MoneySourceConfig>) = book.setSources(pkg, sources)
    override fun setConfig(cfg: MoneyConfigWire) = book.setConfig(cfg)
    override fun summary(period: MoneyPeriod, currency: String?, nowMs: Long, utcOffsetMin: Int) =
        book.summary(period, currency, nowMs, utcOffsetMin)
    override fun rows(filter: MoneyFilter, offset: UInt, limit: UInt) = book.rows(filter, offset, limit)
}

/** What goes to the PCs. */
interface MoneySender {
    fun setConfig(cfg: MoneyConfigWire)
    fun sendBatch(pcId: String, batch: MoneyBatch)
}

/**
 * What a notification gives Money: the same title and text the PC gets, because both come from
 * the one reading ([readNotification]) and the one Rust function that makes them
 * ([toWire], `notifFromInput`). Null for what the PC does not show either.
 */
fun moneyNoticeFrom(input: NotifInput, toWire: (NotifInput) -> NotifWire? = ::notifFromInput): MoneyNoticeWire? {
    val wire = toWire(input) ?: return null
    return MoneyNoticeWire(
        key = wire.key,
        `package` = wire.`package`,
        appLabel = wire.appLabel ?: wire.`package`,
        title = wire.title,
        text = wire.text,
        postedMs = wire.postedMs,
        whenMs = wire.whenMs,
    )
}

/**
 * The notices of the [items] whose app is a Money source, whatever the forwarding filter says.
 * An item of any other app is not read at all: nothing of its text is copied.
 */
fun <T> moneyNotices(
    items: List<T>,
    packageOf: (T) -> String,
    wants: (String) -> Boolean,
    read: (T) -> MoneyNoticeWire?,
): List<MoneyNoticeWire> = items.filter { wants(packageOf(it)) }.mapNotNull(read)

/** Reads one notification for Money, with the same reading the PC's copy comes from. */
fun readMoneyNotice(sbn: StatusBarNotification, labelOf: (String) -> String?): MoneyNoticeWire? =
    moneyNoticeFrom(readNotification(sbn, labelOf))

/** What became of a row the phone's own user added, edited or deleted: they are told why. */
enum class HandResult { Saved, Unsaved, Gone, Full, Refused, NoBook }

/** The book's fixed words (`correct` in `book.rs`); no value is ever in them. */
private const val BOOK_FULL = "the book is full"
private const val BAD_CHANGE = "invalid change"

private class Cursor(val epoch: String?, val seq: ULong)

/**
 * The phone's Money: one book per process, and one serial queue in which everything about it
 * runs (opening, ingest, corrections, settings, saving, answering a PC), so a slow save never
 * holds up the link's queue or the notifications. Nothing is logged but counts, durations and
 * result codes.
 *
 * Save, then tell: a change is sent to the PCs only once it is on the disk. A failed save sends
 * nothing, keeps the change in memory and is retried with the next change or request.
 * [scope] must run one thing at a time.
 */
class MoneyHub(
    private val store: MoneyStore,
    private val open: (ByteArray?) -> MoneyLedger,
    private val sender: MoneySender,
    private val scope: CoroutineScope,
    private val now: () -> Long,
    private val installed: (String) -> Boolean,
    private val readActive: (Set<String>) -> List<MoneyNoticeWire>,
    private val retryMs: Long = 30_000,
    private val log: (String) -> Unit = {},
) {
    // ---- only in the queue ----
    private var book: MoneyLedger? = null
    private var dirty = false
    private var rescanWanted = true
    private var lastTry = 0L
    private var retryQueued = false

    /** The cursor each connected PC last asked with. */
    private val asked = HashMap<String, Cursor>()

    /** The apps with a source; null until the book has been opened. Read from any thread. */
    @Volatile private var packages: Set<String>? = null

    private val mutableChanges = MutableStateFlow(0L)

    /** Grows with every change of the book in memory, saved or not, and when it opens: the screen reads again. */
    val changes: StateFlow<Long> = mutableChanges

    private val mutableConfig = MutableStateFlow<MoneyConfigWire?>(null)

    /** The settings as the book has them now; null until it is open. */
    val config: StateFlow<MoneyConfigWire?> = mutableConfig

    private val mutableUnsaved = MutableStateFlow(false)

    /** A change is in memory and the last save of it failed. Cleared by the next save that works. */
    val unsaved: StateFlow<Boolean> = mutableUnsaved

    private fun touched(b: MoneyLedger) {
        mutableConfig.value = b.config()
        mutableChanges.value++
    }

    private val pending = ArrayList<MoneyNoticeWire>()
    private var drainQueued = false

    private fun post(block: () -> Unit) {
        scope.launch {
            try {
                block()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                log("money task failed ${e.javaClass.simpleName}")
            }
        }
    }

    private suspend fun <T> run(block: () -> T): T = scope.async { block() }.await()

    /** Resolves once everything queued before it has run. */
    suspend fun idle() = run { }

    /**
     * Whether a notification of [pkg] is wanted. A cheap check for the thread that receives the
     * notifications. Before the book is open nothing is wanted: the opening reads the active
     * notifications again.
     */
    fun wants(pkg: String): Boolean {
        val set = packages
        if (set == null) {
            post { ledger(force = false) }
            return false
        }
        return pkg in set
    }

    /** Notices read from the notifications as they arrive. Several at once become one ingest and one save. */
    fun capture(notices: List<MoneyNoticeWire>) {
        if (notices.isEmpty()) return
        val start = synchronized(pending) {
            pending += notices
            (!drainQueued).also { drainQueued = true }
        }
        if (start) post(::drain)
    }

    /** The sources may have changed, or the listener just connected: read the active notifications again. */
    fun rescan() = post {
        if (ledger(force = false) != null) rescanNow()
    }

    /** Tries to open the book now, whatever the pause since the last try (the screen's own button). */
    fun retryOpen() = post { if (book == null) ledger(force = true) }

    /** Saves what is unsaved, now (the screen's "try again"). */
    fun retrySave() = post { settle() }

    /** Runs [block] on the book in the queue, never on the caller's thread; null without a book or when it fails. */
    private suspend fun <T : Any> read(block: (MoneyLedger) -> T): T? = run {
        val b = ledger(force = false) ?: return@run null
        try {
            block(b)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            log("money read failed ${e.javaClass.simpleName}")
            null
        }
    }

    suspend fun summary(period: MoneyPeriod, currency: String?, nowMs: Long, utcOffsetMin: Int): MoneySummary? =
        read { it.summary(period, currency, nowMs, utcOffsetMin) }

    suspend fun rows(filter: MoneyFilter, offset: UInt, limit: UInt): List<MoneyRow>? =
        read { it.rows(filter, offset, limit) }

    suspend fun categories(): List<String> = read { it.categories() }.orEmpty()

    /** The phone's own user changes sources: no right to manage is needed for one's own phone. */
    suspend fun setSourcesHere(pkg: String, sources: List<MoneySourceConfig>): ActionResult = setSources(true, pkg, sources)

    /**
     * Changes the settings (retention, matching window, limits) from the book's current ones, in the queue, so a
     * copy the screen read earlier never undoes what a PC changed since. `OK` once saved (or nothing changed),
     * `FAILED` when there is no book or the save failed (the change stays in memory and is shown).
     */
    suspend fun updateConfig(change: (MoneyConfigWire) -> MoneyConfigWire): ActionResult = run {
        val b = ledger(force = true) ?: return@run ActionResult.FAILED
        val changed = try {
            b.setConfig(change(b.config()))
        } catch (e: Exception) {
            return@run ActionResult.FAILED
        }
        if (changed) {
            dirty = true
            touched(b)
        }
        if (settle()) ActionResult.OK else ActionResult.FAILED
    }

    /** A PC left (or was removed): it gets nothing unasked any more. */
    fun forget(pcId: String) = post { asked.remove(pcId) }

    /** A PC asks for everything after [seq] of [epoch]; its cursor is remembered while it is connected. */
    fun since(pcId: String, epoch: String?, seq: ULong) = post {
        // Remembered first: a book that opens later answers every PC that asked meanwhile.
        asked[pcId] = Cursor(epoch, seq)
        val wasOpen = book != null
        val b = ledger(force = true) ?: return@post
        // Opening has just answered this PC with the others.
        if (!wasOpen) return@post
        if (dirty) {
            // Save first. A success sends to every PC that asked, this one included.
            settle()
        } else {
            sender.sendBatch(pcId, b.since(epoch, seq))
        }
    }

    /** `OK`: applied or already so. `GONE`: the book does not have it. `FAILED`: no book, or the save failed. */
    suspend fun correct(op: MoneyOp): ActionResult = when (byHand(op)) {
        HandResult.Saved -> ActionResult.OK
        HandResult.Gone, HandResult.Full, HandResult.Refused -> ActionResult.GONE
        HandResult.Unsaved, HandResult.NoBook -> ActionResult.FAILED
    }

    /** The same change, with the reason it was not taken: a PC only hears `GONE`. */
    suspend fun byHand(op: MoneyOp): HandResult = run {
        val b = ledger(force = true) ?: return@run HandResult.NoBook
        val changed = try {
            b.correct(op, now() / 1000)
        } catch (e: MoneyException.Rejected) {
            return@run when (e.detail) {
                BOOK_FULL -> HandResult.Full
                BAD_CHANGE -> HandResult.Refused
                else -> HandResult.Gone
            }
        } catch (e: Exception) {
            return@run HandResult.NoBook
        }
        if (changed) {
            dirty = true
            touched(b)
        }
        if (settle()) HandResult.Saved else HandResult.Unsaved
    }

    /** Rows a PC read before this book did. `OK`: they are all in and saved. `FAILED`: no book, no room, or the save failed. */
    suspend fun addOlder(records: List<MoneyRecord>): ActionResult = run {
        val b = ledger(force = true) ?: return@run ActionResult.FAILED
        val changed = try {
            b.addOlder(records, now() / 1000)
        } catch (e: Exception) {
            return@run ActionResult.FAILED
        }
        if (changed) {
            dirty = true
            touched(b)
        }
        if (settle()) ActionResult.OK else ActionResult.FAILED
    }

    /**
     * Replaces the Money sources of an app, when the PC may manage the phone's settings ([mayManage],
     * read by the caller when the request ran, so a switch turned off a moment ago counts). An app
     * that is not installed is `GONE`; an empty list (removing) is always allowed.
     */
    suspend fun setSources(mayManage: Boolean, pkg: String, sources: List<MoneySourceConfig>): ActionResult = run {
        if (!mayManage) return@run ActionResult.NOT_ALLOWED
        if (sources.isNotEmpty() && !installed(pkg)) return@run ActionResult.GONE
        val b = ledger(force = true) ?: return@run ActionResult.FAILED
        val changed = try {
            b.setSources(pkg, sources)
        } catch (e: Exception) {
            return@run ActionResult.FAILED
        }
        if (changed) {
            dirty = true
            packages = b.config().apps.map { it.`package` }.toSet()
            touched(b)
        }
        if (!settle()) return@run ActionResult.FAILED
        if (changed) rescanNow()
        ActionResult.OK
    }

    // ---- in the queue ----

    private fun drain() {
        val batch = synchronized(pending) {
            ArrayList(pending).also {
                pending.clear()
                drainQueued = false
            }
        }
        // A book that cannot be had now: these are read again from the active ones at the next try.
        val b = ledger(force = false)
        if (b == null) {
            rescanWanted = true
            return
        }
        ingest(b, batch)
    }

    private fun ingest(b: MoneyLedger, batch: List<MoneyNoticeWire>) {
        if (batch.isEmpty()) return
        val changed = b.ingest(batch, now() / 1000)
        log("money ingest notices=${batch.size} changed=$changed")
        if (changed) {
            dirty = true
            touched(b)
        }
        settle()
    }

    private fun rescanNow() {
        val b = book ?: return
        val set = packages ?: return
        try {
            ingest(b, readActive(set))
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            log("money rescan failed ${e.javaClass.simpleName}")
        }
    }

    /** The one book of the process; opening it again is tried when asked, or after [retryMs]. */
    private fun ledger(force: Boolean): MoneyLedger? {
        book?.let { return it }
        val t = now()
        if (!force && lastTry != 0L && t - lastTry < retryMs) return null
        lastTry = t
        val opened = store.load(open)
        if (opened == null) {
            // Nothing is wanted from an app until the book is there; a newer file never will be.
            if (store.state.value == MoneyState.TooNew) packages = emptySet() else retryLater()
            return null
        }
        book = opened
        val cfg = opened.config()
        packages = cfg.apps.map { it.`package` }.toSet()
        touched(opened)
        // A PC that connects later gets this too: the link keeps the latest.
        sender.setConfig(cfg)
        // A new book is saved now, so the epoch a PC is told is the one that is on the disk.
        dirty = !store.hasFile()
        if (dirty) settle() else for ((pc, cursor) in asked) sender.sendBatch(pc, opened.since(cursor.epoch, cursor.seq))
        if (rescanWanted) {
            rescanWanted = false
            rescanNow()
        }
        return opened
    }

    private fun retryLater() {
        if (retryQueued) return
        retryQueued = true
        scope.launch {
            delay(retryMs)
            post {
                retryQueued = false
                if (book == null) ledger(force = true)
            }
        }
    }

    /** Saves what is unsaved; true when nothing is unsaved afterwards. */
    private fun settle(): Boolean {
        if (!dirty) return true
        val b = book ?: return false
        val started = now()
        val ok = store.save(b.toBytes())
        log("money save ms=${now() - started} ok=$ok")
        mutableUnsaved.value = !ok
        if (!ok) return false
        dirty = false
        val cfg = b.config()
        packages = cfg.apps.map { it.`package` }.toSet()
        sender.setConfig(cfg)
        for ((pc, cursor) in asked) sender.sendBatch(pc, b.since(cursor.epoch, cursor.seq))
        return true
    }
}
