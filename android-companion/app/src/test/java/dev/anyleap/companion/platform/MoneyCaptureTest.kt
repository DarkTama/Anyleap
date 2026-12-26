package dev.anyleap.companion.platform

import dev.anyleap.companion.data.KeyWrapper
import dev.anyleap.companion.data.MoneyState
import dev.anyleap.companion.data.MoneyStore
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicInteger
import javax.crypto.AEADBadTagException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import uniffi.anyleap_proto.ActionResult
import uniffi.anyleap_proto.MoneyAppSources
import uniffi.anyleap_proto.MoneyBatch
import uniffi.anyleap_proto.MoneyConfigWire
import uniffi.anyleap_proto.MoneyDirectionFilter
import uniffi.anyleap_proto.MoneyFilter
import uniffi.anyleap_proto.MoneyPeriod
import uniffi.anyleap_proto.MoneyRow
import uniffi.anyleap_proto.MoneySummary
import uniffi.anyleap_proto.MoneyException
import uniffi.anyleap_proto.MoneyNoticeWire
import uniffi.anyleap_proto.MoneyOp
import uniffi.anyleap_proto.MoneyRecord
import uniffi.anyleap_proto.MoneySourceConfig
import uniffi.anyleap_proto.MoneySourceType
import uniffi.anyleap_proto.NotifInput
import uniffi.anyleap_proto.NotifWire
import uniffi.anyleap_proto.TransactionRetention

/** Made-up apps and amounts only. */
class MoneyCaptureTest {
    @get:Rule val tmp = TemporaryFolder()
    private val executor = Executors.newSingleThreadExecutor()

    @After fun stop() = executor.shutdownNow().let { }

    private class Wrapper : KeyWrapper {
        var failWrap: Exception? = null
        var failUnwrap: Exception? = null
        var wraps = 0
        override fun wrap(plain: ByteArray): ByteArray {
            failWrap?.let { throw it }
            wraps++
            return byteArrayOf(7) + plain
        }
        override fun unwrap(blob: ByteArray): ByteArray {
            failUnwrap?.let { throw it }
            if (blob.isEmpty() || blob[0] != 7.toByte()) throw AEADBadTagException()
            return blob.copyOfRange(1, blob.size)
        }
    }

    private val source = MoneySourceConfig("s1", MoneySourceType.BANK, "bank", true, null)
    private fun config(vararg packages: String, revision: ULong = 1uL) = MoneyConfigWire(
        revision, true, packages.map { MoneyAppSources(it, listOf(source)) }, TransactionRetention.ONE_YEAR, 5u,
        emptyList(), emptyList(),
    )

    private class Ledger(var cfg: MoneyConfigWire) : MoneyLedger {
        val ingests = mutableListOf<List<MoneyNoticeWire>>()
        val sinceCalls = mutableListOf<Pair<String?, ULong>>()
        var changes = true
        var setConfigChanges = true
        var correct: () -> Boolean = { true }
        var top = 0uL
        override fun ingest(notices: List<MoneyNoticeWire>, nowUnix: Long): Boolean {
            ingests += notices
            if (changes) top++
            return changes
        }
        override fun toBytes() = "book-$top".toByteArray()
        override fun since(epoch: String?, seq: ULong): MoneyBatch {
            sinceCalls += epoch to seq
            return MoneyBatch("e1", 0uL, emptyList(), top, false)
        }
        val correctedAt = mutableListOf<Long>()
        override fun correct(op: MoneyOp, nowUnix: Long): Boolean {
            correctedAt += nowUnix
            return correct.invoke().also { if (it) top++ }
        }
        override fun categories() = listOf("Food")
        var addOlder: () -> Boolean = { true }
        val olderAt = mutableListOf<Long>()
        override fun addOlder(records: List<MoneyRecord>, nowUnix: Long): Boolean {
            olderAt += nowUnix
            return addOlder.invoke().also { if (it) top++ }
        }
        override fun config() = cfg
        var readThread: String? = null
        var readFails: Exception? = null
        val configSets = mutableListOf<MoneyConfigWire>()
        override fun summary(period: MoneyPeriod, currency: String?, nowMs: Long, utcOffsetMin: Int): MoneySummary {
            readThread = Thread.currentThread().name
            readFails?.let { throw it }
            return MoneySummary(null, emptyList(), 0L, 0u, 0L, 0u, 0L, 0u, emptyList(), 0u, emptyList(), emptyList())
        }
        override fun rows(filter: MoneyFilter, offset: UInt, limit: UInt): List<MoneyRow> {
            readThread = Thread.currentThread().name
            readFails?.let { throw it }
            return emptyList()
        }
        override fun setConfig(cfg: MoneyConfigWire): Boolean {
            configSets += cfg
            if (!setConfigChanges) return false
            this.cfg = cfg.copy(revision = this.cfg.revision + 1uL)
            top++
            return true
        }
        override fun setSources(pkg: String, sources: List<MoneySourceConfig>): Boolean {
            cfg = config(cfg, pkg, sources)
            top++
            return true
        }
        private fun config(c: MoneyConfigWire, pkg: String, sources: List<MoneySourceConfig>) =
            c.copy(apps = c.apps.filter { it.`package` != pkg } + sources.let { if (it.isEmpty()) emptyList() else listOf(MoneyAppSources(pkg, it)) }, revision = c.revision + 1uL)
    }

    private class Sender : MoneySender {
        val configs = mutableListOf<MoneyConfigWire>()
        val batches = mutableListOf<Pair<String, MoneyBatch>>()
        override fun setConfig(cfg: MoneyConfigWire) { configs += cfg }
        override fun sendBatch(pcId: String, batch: MoneyBatch) { batches += pcId to batch }
    }

    private inner class Rig(startWith: MoneyConfigWire = config("com.example.bank")) {
        val wrapper = Wrapper()
        val ledger = Ledger(startWith)
        val sender = Sender()
        val opened = AtomicInteger()
        var openFails: Throwable? = null
        var active: List<MoneyNoticeWire> = emptyList()
        var readActiveCalls = 0
        var manage = true
        val installedApps = mutableSetOf("com.example.bank", "com.example.wallet")
        var clock = 10_000L
        val store = MoneyStore(tmp.root, wrapper) { clock++ }
        val hub = MoneyHub(
            store = store,
            open = { bytes ->
                opened.incrementAndGet()
                openFails?.let { throw it }
                ledger.also { if (bytes != null) it.top = it.top }
            },
            sender = sender,
            scope = CoroutineScope(SupervisorJob() + executor.asCoroutineDispatcher()),
            now = { clock },
            installed = { it in installedApps },
            readActive = { pk -> readActiveCalls++; active.filter { it.`package` in pk } },
            retryMs = 1_000_000,
        )
        fun settle() = runBlocking { hub.idle() }
        /** The book is open, as it is once the listener or the link has used it. */
        fun open() { hub.rescan(); settle() }
    }

    private fun notice(key: String = "k1", pkg: String = "com.example.bank", text: String = "Paid 5.000") =
        MoneyNoticeWire(key, pkg, "Example Bank", "Title", text, 2_000L, 1_900L)

    // ---- capture ----

    @Test
    fun an_app_off_in_the_filter_is_still_captured() {
        val rig = Rig()
        rig.open()
        // The forwarding filter has no say: the package is a Money source, so it is wanted.
        val isForwarded = { _: String -> false }
        val read = mutableListOf<String>()
        val items = listOf("com.example.bank", "com.example.game", "com.example.bank")
        val got = moneyNotices(items, { it }, rig.hub::wants) { read += it; notice(key = "k${read.size}", pkg = it) }
        assertEquals(2, got.size)
        assertFalse(isForwarded("com.example.bank"))
        rig.hub.capture(got)
        rig.settle()
        assertEquals(2, rig.ledger.ingests.flatten().size)
    }

    @Test
    fun a_notification_of_an_app_without_sources_is_never_read() {
        val rig = Rig()
        rig.open()
        var reads = 0
        val got = moneyNotices(listOf("com.example.game", "com.example.chat"), { it }, rig.hub::wants) { reads++; notice() }
        assertTrue(got.isEmpty())
        assertEquals(0, reads)
    }

    @Test
    fun text_equals_what_the_pc_gets() {
        val input = NotifInput(
            key = "k", `package` = "com.example.bank", appLabel = "Example Bank", ongoing = false, groupSummary = false,
            clearable = true, canReply = false, title = "  Raw title ", text = "short", bigText = "long text", subText = "",
            template = null, category = null, shortcut = null, conversationTitle = null, isGroup = false,
            hasMessagingUser = false, messages = emptyList(), postedMs = 5_000L, whenMs = 4_000L,
        )
        // What the PC gets is what the Rust core makes of the same input; Money asks it the same way.
        val wire = NotifWire(
            key = "k", `package` = "com.example.bank", appLabel = null, title = "Raw title", text = "long text",
            postedMs = 5_000L, whenMs = 4_000L, shortcut = null, conversationTitle = null, isGroup = false,
            isMessaging = false, messages = emptyList(), canReply = false, clearable = true,
        )
        var seen: NotifInput? = null
        val notice = moneyNoticeFrom(input) { seen = it; wire }!!
        assertEquals(input, seen)
        assertEquals(wire.title, notice.title)
        assertEquals(wire.text, notice.text)
        assertEquals(4_000L, notice.whenMs)
        assertEquals(5_000L, notice.postedMs)
        assertEquals("k", notice.key)
        // No label known: the package stands in.
        assertEquals("com.example.bank", notice.appLabel)
        // What the PC does not show, Money does not read.
        assertNull(moneyNoticeFrom(input) { null })
    }

    @Test
    fun notices_that_arrive_together_are_one_ingest_and_one_save() {
        val rig = Rig()
        rig.open()
        val wraps = rig.wrapper.wraps
        // Hold the queue while they arrive, as a burst does.
        val release = java.util.concurrent.CountDownLatch(1)
        executor.submit { release.await() }
        repeat(5) { rig.hub.capture(listOf(notice(key = "k$it"))) }
        release.countDown()
        rig.settle()
        assertEquals(1, rig.ledger.ingests.count { it.isNotEmpty() })
        assertEquals(5, rig.ledger.ingests.flatten().size)
        assertEquals(wraps + 1, rig.wrapper.wraps)
    }

    @Test
    fun the_listener_and_the_link_get_the_same_single_book() {
        val rig = Rig()
        rig.hub.capture(listOf(notice()))
        rig.hub.since("pc", null, 0uL)
        rig.settle()
        assertEquals(1, rig.opened.get())
    }

    @Test
    fun the_config_is_sent_once_when_the_book_opens() {
        val rig = Rig()
        rig.hub.since("pc", null, 0uL)
        rig.settle()
        assertTrue(rig.sender.configs.isNotEmpty() && rig.sender.configs.all { it == rig.ledger.cfg })
        assertTrue(rig.hub.wants("com.example.bank"))
    }

    // ---- save, then tell ----

    @Test
    fun a_change_is_sent_to_a_connected_pc_unasked() {
        val rig = Rig()
        rig.hub.since("pc1", "e1", 3uL)
        rig.settle()
        assertEquals(1, rig.sender.batches.size)
        rig.hub.capture(listOf(notice()))
        rig.settle()
        assertEquals(2, rig.sender.batches.size)
        assertEquals("pc1", rig.sender.batches.last().first)
        // With the cursor that PC asked with.
        assertEquals("e1" to 3uL, rig.ledger.sinceCalls.last())
    }

    @Test
    fun nothing_is_sent_to_a_pc_that_never_asked() {
        val rig = Rig()
        rig.hub.capture(listOf(notice()))
        rig.settle()
        assertTrue(rig.sender.batches.isEmpty())
        rig.hub.since("pc1", null, 0uL)
        rig.hub.forget("pc1")
        rig.settle()
        val after = rig.sender.batches.size
        rig.hub.capture(listOf(notice(key = "k2")))
        rig.settle()
        assertEquals(after, rig.sender.batches.size)
    }

    @Test
    fun a_failed_save_sends_no_batch() {
        val rig = Rig()
        rig.hub.since("pc1", null, 0uL)
        rig.settle()
        val batches = rig.sender.batches.size
        val configs = rig.sender.configs.size
        rig.wrapper.failWrap = IllegalStateException("disk full")
        rig.hub.capture(listOf(notice()))
        rig.settle()
        assertEquals(batches, rig.sender.batches.size)
        assertEquals(configs, rig.sender.configs.size)
        // The change stays in memory and goes out with the next save.
        rig.wrapper.failWrap = null
        rig.hub.capture(listOf(notice(key = "k2")))
        rig.settle()
        assertEquals(batches + 1, rig.sender.batches.size)
        assertEquals(2, rig.ledger.top.toInt())
    }

    @Test
    fun since_saves_first_and_answers_once() {
        val rig = Rig()
        rig.hub.capture(listOf(notice()))
        rig.settle()
        rig.wrapper.failWrap = IllegalStateException("disk full")
        rig.hub.capture(listOf(notice(key = "k2")))
        rig.settle()
        rig.wrapper.failWrap = null
        val before = rig.sender.batches.size
        rig.hub.since("pc1", null, 0uL)
        rig.settle()
        // The unsaved change was saved first, and the PC got exactly one answer.
        assertEquals(before + 1, rig.sender.batches.size)
    }

    @Test
    fun since_with_an_unsaved_change_that_cannot_be_saved_sends_nothing() {
        val rig = Rig()
        rig.hub.capture(listOf(notice()))
        rig.settle()
        rig.wrapper.failWrap = IllegalStateException("disk full")
        rig.hub.capture(listOf(notice(key = "k2")))
        rig.settle()
        val before = rig.sender.batches.size
        rig.hub.since("pc1", null, 0uL)
        rig.settle()
        assertEquals(before, rig.sender.batches.size)
    }

    @Test
    fun an_empty_answer_is_still_an_answer() {
        val rig = Rig()
        rig.hub.since("pc1", "e1", 9uL)
        rig.settle()
        assertEquals(1, rig.sender.batches.size)
        assertTrue(rig.sender.batches.single().second.items.isEmpty())
    }

    // ---- a book that cannot be had ----

    @Test
    fun a_keystore_failure_never_replaces_the_file() {
        val rig = Rig()
        rig.hub.capture(listOf(notice()))
        rig.settle()
        val file = java.io.File(tmp.root, "money.bin")
        val before = file.readBytes()
        // A new process: the Keystore fails for the moment.
        val again = Rig()
        again.wrapper.failUnwrap = java.security.ProviderException("busy")
        again.hub.capture(listOf(notice(key = "k9")))
        again.hub.since("pc1", null, 0uL)
        again.settle()
        assertEquals(MoneyState.Unavailable, again.store.state.value)
        assertTrue(again.sender.batches.isEmpty())
        assertEquals(before.toList(), file.readBytes().toList())
        assertTrue(tmp.root.listFiles()!!.none { it.name.contains("bad") })
    }

    @Test
    fun notifications_are_read_again_from_the_active_ones_at_the_next_try() {
        val rig = Rig()
        rig.wrapper.failUnwrap = java.security.ProviderException("busy")
        // A file exists, so the Keystore is needed.
        java.io.File(tmp.root, "money.bin").writeBytes(byteArrayOf(7, 1, 2))
        rig.active = listOf(notice(key = "was-active"))
        rig.hub.capture(listOf(notice(key = "lost")))
        rig.settle()
        assertTrue(rig.ledger.ingests.isEmpty())
        rig.wrapper.failUnwrap = null
        // The next request retries, and the active notifications are read again.
        rig.hub.since("pc1", null, 0uL)
        rig.settle()
        assertEquals(listOf("was-active"), rig.ledger.ingests.flatten().map { it.key })
    }

    @Test
    fun a_pc_that_asked_while_the_book_was_unavailable_is_answered_when_it_opens() {
        val rig = Rig()
        java.io.File(tmp.root, "money.bin").writeBytes(byteArrayOf(7, 1, 2))
        rig.wrapper.failUnwrap = java.security.ProviderException("busy")
        rig.hub.since("pc1", "e1", 4uL)
        rig.settle()
        assertTrue(rig.sender.batches.isEmpty())
        rig.wrapper.failUnwrap = null
        // The next request (from another PC) opens the book; both PCs hear from it.
        rig.hub.since("pc2", null, 0uL)
        rig.settle()
        assertEquals(setOf("pc1", "pc2"), rig.sender.batches.map { it.first }.toSet())
        assertEquals(1, rig.sender.batches.count { it.first == "pc2" })
    }

    @Test
    fun a_new_book_is_saved_when_it_opens() {
        val rig = Rig()
        assertFalse(java.io.File(tmp.root, "money.bin").exists())
        rig.open()
        // So the epoch a PC is told is on the disk, also if the phone restarts before any change.
        assertTrue(java.io.File(tmp.root, "money.bin").exists())
        assertEquals(1, rig.wrapper.wraps)
    }

    @Test
    fun a_newer_file_is_left_alone() {
        val rig = Rig()
        java.io.File(tmp.root, "money.bin").writeBytes(byteArrayOf(7, 1, 2))
        rig.openFails = MoneyException.TooNew()
        val before = java.io.File(tmp.root, "money.bin").readBytes()
        rig.hub.capture(listOf(notice()))
        rig.hub.since("pc1", null, 0uL)
        rig.settle()
        assertEquals(MoneyState.TooNew, rig.store.state.value)
        assertTrue(rig.sender.batches.isEmpty())
        assertEquals(before.toList(), java.io.File(tmp.root, "money.bin").readBytes().toList())
        assertFalse(rig.hub.wants("com.example.bank"))
        val result = runBlocking { rig.hub.correct(MoneyOp.Nickname("sa_x", null)) }
        assertEquals(ActionResult.FAILED, result)
    }

    @Test
    fun an_unreadable_file_is_set_aside_and_kept() {
        val rig = Rig()
        java.io.File(tmp.root, "money.bin").writeBytes(byteArrayOf(7, 1, 2))
        var first = true
        rig.openFails = null
        val hub = MoneyHub(
            store = rig.store,
            open = { bytes -> if (bytes != null && first) { first = false; throw MoneyException.Unreadable("Syntax") } else rig.ledger },
            sender = rig.sender,
            scope = CoroutineScope(SupervisorJob() + executor.asCoroutineDispatcher()),
            now = { 1L }, installed = { true }, readActive = { emptyList() }, retryMs = 1_000_000,
        )
        hub.capture(listOf(notice()))
        runBlocking { hub.idle() }
        assertEquals(MoneyState.Ready(setAside = true), rig.store.state.value)
        assertEquals(1, tmp.root.listFiles()!!.count { it.name.startsWith("money.bin.bad-") })
        assertEquals(1, rig.ledger.ingests.size)
    }

    // ---- requests from a PC ----

    @Test
    fun older_rows_are_ok_only_once_they_are_saved_and_the_pcs_are_told() {
        val rig = Rig()
        rig.settle()
        rig.hub.since("pc1", null, 0uL)
        runBlocking { rig.hub.idle() }
        val told = rig.sender.batches.size
        assertEquals(ActionResult.OK, runBlocking { rig.hub.addOlder(emptyList()) })
        assertEquals("book-1", String(rig.store.load { it!! }!!))
        assertEquals(told + 1, rig.sender.batches.size)
        // Already there: nothing new, still OK.
        rig.ledger.addOlder = { false }
        assertEquals(ActionResult.OK, runBlocking { rig.hub.addOlder(emptyList()) })
        assertEquals(told + 1, rig.sender.batches.size)
    }

    @Test
    fun older_rows_whose_save_fails_are_failed_until_a_later_save_works() {
        val rig = Rig()
        rig.settle()
        rig.wrapper.failWrap = IllegalStateException("disk full")
        assertEquals(ActionResult.FAILED, runBlocking { rig.hub.addOlder(emptyList()) })
        // The repeat adds nothing, and may not say OK while the first is unsaved.
        rig.ledger.addOlder = { false }
        assertEquals(ActionResult.FAILED, runBlocking { rig.hub.addOlder(emptyList()) })
        rig.wrapper.failWrap = null
        assertEquals(ActionResult.OK, runBlocking { rig.hub.addOlder(emptyList()) })
    }

    @Test
    fun older_rows_a_full_book_refuses_are_failed_never_gone() {
        val rig = Rig()
        rig.ledger.addOlder = { throw MoneyException.Rejected("the book is full") }
        assertEquals(ActionResult.FAILED, runBlocking { rig.hub.addOlder(emptyList()) })
    }

    @Test
    fun correcting_an_unknown_record_is_gone() {
        val rig = Rig()
        rig.ledger.correct = { throw MoneyException.Rejected("cannot classify") }
        assertEquals(ActionResult.GONE, runBlocking { rig.hub.correct(MoneyOp.Resolve("e1", null, true)) })
    }

    @Test
    fun a_correction_is_ok_applied_or_already_so() {
        val rig = Rig()
        assertEquals(ActionResult.OK, runBlocking { rig.hub.correct(MoneyOp.Resolve("e1", null, true)) })
        rig.ledger.correct = { false }
        assertEquals(ActionResult.OK, runBlocking { rig.hub.correct(MoneyOp.Resolve("e1", null, true)) })
    }

    @Test
    fun a_correction_whose_save_fails_is_failed_and_kept_in_memory() {
        val rig = Rig()
        rig.settle()
        rig.wrapper.failWrap = IllegalStateException("disk full")
        assertEquals(ActionResult.FAILED, runBlocking { rig.hub.correct(MoneyOp.Resolve("e1", null, true)) })
        assertEquals(1, rig.ledger.top.toInt())
    }

    @Test
    fun an_unexpected_failure_of_the_book_is_failed() {
        val rig = Rig()
        rig.ledger.correct = { error("boom") }
        assertEquals(ActionResult.FAILED, runBlocking { rig.hub.correct(MoneyOp.Resolve("e1", null, true)) })
    }

    @Test
    fun a_correction_is_judged_by_the_clock_of_the_hub() {
        val rig = Rig()
        runBlocking { rig.hub.correct(MoneyOp.Resolve("e1", null, true)) }
        assertEquals(listOf(rig.clock / 1000), rig.ledger.correctedAt)
    }

    @Test
    fun a_row_by_hand_learns_why_it_was_not_taken() {
        val rig = Rig()
        val op = MoneyOp.Remove("manual-a")
        fun said() = runBlocking { rig.hub.byHand(op) }
        assertEquals(HandResult.Saved, said())
        rig.ledger.correct = { throw MoneyException.Rejected("the book is full") }
        assertEquals(HandResult.Full, said())
        rig.ledger.correct = { throw MoneyException.Rejected("invalid change") }
        assertEquals(HandResult.Refused, said())
        rig.ledger.correct = { throw MoneyException.Rejected("not a row added by hand") }
        assertEquals(HandResult.Gone, said())
        rig.ledger.correct = { error("boom") }
        assertEquals(HandResult.NoBook, said())
        rig.ledger.correct = { true }
        rig.wrapper.failWrap = IllegalStateException("disk full")
        assertEquals(HandResult.Unsaved, said())
    }

    @Test
    fun sources_need_the_manage_right() {
        val rig = Rig()
        rig.manage = false
        val result = runBlocking { rig.hub.setSources(rig.manage, "com.example.wallet", listOf(source)) }
        assertEquals(ActionResult.NOT_ALLOWED, result)
        assertEquals(1, rig.ledger.cfg.apps.size)
        rig.manage = true
        assertEquals(ActionResult.OK, runBlocking { rig.hub.setSources(rig.manage, "com.example.wallet", listOf(source)) })
        assertEquals(2, rig.ledger.cfg.apps.size)
        assertTrue(rig.hub.wants("com.example.wallet"))
    }

    @Test
    fun a_source_for_an_app_that_is_not_installed_is_gone_but_removing_is_allowed() {
        val rig = Rig()
        assertEquals(ActionResult.GONE, runBlocking { rig.hub.setSources(rig.manage, "com.example.missing", listOf(source)) })
        assertEquals(1, rig.ledger.cfg.apps.size)
        rig.installedApps.clear()
        assertEquals(ActionResult.OK, runBlocking { rig.hub.setSources(rig.manage, "com.example.bank", emptyList()) })
        assertEquals(0, rig.ledger.cfg.apps.size)
        assertFalse(rig.hub.wants("com.example.bank"))
    }

    @Test
    fun new_sources_read_the_active_notifications_again() {
        val rig = Rig()
        rig.open()
        rig.active = listOf(notice(key = "already-there", pkg = "com.example.wallet"))
        runBlocking { rig.hub.setSources(rig.manage, "com.example.wallet", listOf(source)) }
        assertEquals(listOf("already-there"), rig.ledger.ingests.flatten().map { it.key })
    }

    @Test
    fun nothing_from_a_failed_save_is_reported_ok_for_sources() {
        val rig = Rig()
        rig.settle()
        rig.wrapper.failWrap = IllegalStateException("disk full")
        assertEquals(ActionResult.FAILED, runBlocking { rig.hub.setSources(rig.manage, "com.example.wallet", listOf(source)) })
    }

    // ---- what the screen asks (step 2) ----

    private val filter = MoneyFilter(MoneyPeriod.MONTH, MoneyDirectionFilter.ALL, null, null, 0L, 0)

    @Test
    fun reads_run_in_the_queue_never_on_the_calling_thread() {
        val rig = Rig()
        val caller = Thread.currentThread().name
        assertEquals(emptyList<MoneyRow>(), runBlocking { rig.hub.rows(filter, 0u, 20u) })
        assertTrue(runBlocking { rig.hub.summary(MoneyPeriod.WEEK, null, 0L, 0) } != null)
        assertTrue(rig.ledger.readThread != null && rig.ledger.readThread != caller)
    }

    @Test
    fun a_read_without_a_book_or_with_a_failing_book_is_null_not_a_throw() {
        val broken = Rig()
        broken.openFails = IllegalStateException("keystore")
        assertNull(runBlocking { broken.hub.rows(filter, 0u, 20u) })
        val rig = Rig()
        rig.open()
        rig.ledger.readFails = IllegalStateException("boom")
        assertNull(runBlocking { rig.hub.summary(MoneyPeriod.TODAY, null, 0L, 0) })
    }

    @Test
    fun the_phones_own_user_needs_no_manage_right_for_sources() {
        val rig = Rig()
        rig.manage = false
        assertEquals(ActionResult.NOT_ALLOWED, runBlocking { rig.hub.setSources(rig.manage, "com.example.wallet", listOf(source)) })
        assertEquals(ActionResult.OK, runBlocking { rig.hub.setSourcesHere("com.example.wallet", listOf(source)) })
        assertTrue(rig.hub.wants("com.example.wallet"))
    }

    @Test
    fun a_config_change_is_made_on_the_current_config_not_on_a_stale_copy() {
        val rig = Rig()
        rig.open()
        // A PC adds an app after the screen read its copy.
        runBlocking { rig.hub.setSources(true, "com.example.wallet", listOf(source)) }
        val result = runBlocking { rig.hub.updateConfig { it.copy(retention = TransactionRetention.TWO_YEARS) } }
        assertEquals(ActionResult.OK, result)
        val sent = rig.ledger.configSets.last()
        assertEquals(TransactionRetention.TWO_YEARS, sent.retention)
        assertEquals(setOf("com.example.bank", "com.example.wallet"), sent.apps.map { it.`package` }.toSet())
    }

    @Test
    fun a_changed_config_is_saved_then_sent_to_the_pcs_that_asked() {
        val rig = Rig()
        rig.open()
        rig.hub.since("pc1", "e1", 0uL)
        rig.settle()
        val wraps = rig.wrapper.wraps
        val sent = rig.sender.batches.size
        runBlocking { rig.hub.updateConfig { it.copy(transferWindowMinutes = 30u) } }
        assertEquals(wraps + 1, rig.wrapper.wraps)
        assertEquals(sent + 1, rig.sender.batches.size)
        assertEquals(30u, rig.sender.configs.last().transferWindowMinutes)
        assertEquals(30u, rig.hub.config.value!!.transferWindowMinutes)
    }

    @Test
    fun an_unchanged_config_saves_nothing() {
        val rig = Rig()
        rig.open()
        val wraps = rig.wrapper.wraps
        rig.ledger.setConfigChanges = false
        assertEquals(ActionResult.OK, runBlocking { rig.hub.updateConfig { it } })
        assertEquals(wraps, rig.wrapper.wraps)
    }

    @Test
    fun a_failed_save_is_reported_and_shown_until_a_save_works() {
        val rig = Rig()
        rig.open()
        assertFalse(rig.hub.unsaved.value)
        rig.wrapper.failWrap = IllegalStateException("disk full")
        val result = runBlocking { rig.hub.updateConfig { it.copy(retention = TransactionRetention.FOREVER) } }
        assertEquals(ActionResult.FAILED, result)
        assertTrue(rig.hub.unsaved.value)
        // The change is in memory and the screen shows it.
        assertEquals(TransactionRetention.FOREVER, rig.hub.config.value!!.retention)
        rig.wrapper.failWrap = null
        rig.hub.capture(listOf(notice(key = "later")))
        rig.settle()
        assertFalse(rig.hub.unsaved.value)
    }

    @Test
    fun the_change_signal_moves_for_every_change_saved_or_not() {
        val rig = Rig()
        rig.open()
        val at = rig.hub.changes.value
        rig.hub.capture(listOf(notice(key = "a")))
        rig.settle()
        assertTrue(rig.hub.changes.value > at)
        val afterIngest = rig.hub.changes.value
        runBlocking { rig.hub.correct(MoneyOp.Classify("tx1", null)) }
        assertTrue(rig.hub.changes.value > afterIngest)
        val afterCorrect = rig.hub.changes.value
        rig.wrapper.failWrap = IllegalStateException("disk full")
        runBlocking { rig.hub.updateConfig { it.copy(transferWindowMinutes = 45u) } }
        assertTrue(rig.hub.changes.value > afterCorrect)
        // Nothing changed, nothing signalled.
        val still = rig.hub.changes.value
        rig.ledger.changes = false
        rig.hub.capture(listOf(notice(key = "same")))
        rig.settle()
        assertEquals(still, rig.hub.changes.value)
    }

    @Test
    fun an_unavailable_book_can_be_tried_again_at_once() {
        val rig = Rig()
        rig.openFails = IllegalStateException("keystore")
        rig.open()
        assertEquals(MoneyState.Unavailable, rig.store.state.value)
        assertNull(rig.hub.config.value)
        // Within the throttle: a button must not be dead.
        rig.openFails = null
        rig.hub.retryOpen()
        rig.settle()
        assertTrue(rig.store.state.value is MoneyState.Ready)
        assertTrue(rig.hub.config.value != null)
    }

    @Test
    fun a_failed_save_is_tried_again_on_request_and_the_pcs_are_told_once_it_works() {
        val rig = Rig()
        rig.open()
        rig.hub.since("pc1", "e1", 0uL)
        rig.settle()
        rig.wrapper.failWrap = IllegalStateException("disk full")
        runBlocking { rig.hub.updateConfig { it.copy(transferWindowMinutes = 20u) } }
        assertTrue(rig.hub.unsaved.value)
        val sent = rig.sender.batches.size
        rig.wrapper.failWrap = null
        rig.hub.retrySave()
        rig.settle()
        assertFalse(rig.hub.unsaved.value)
        assertEquals(sent + 1, rig.sender.batches.size)
    }
}
