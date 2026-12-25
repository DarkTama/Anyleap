package dev.anyleap.companion.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.anyleap_proto.FromPhone
import uniffi.anyleap_proto.TransferAnswer
import uniffi.anyleap_proto.TransferState

class TransferEngineTest {
    private class FakeSource : Source {
        var detached = 0
        var closed = 0
        override fun detach(): Int {
            detached++
            return 40 + detached
        }

        override fun close() {
            if (detached == 0) closed++
        }
    }

    private class FakePort : TransferPort {
        var ok = true
        val sent = mutableListOf<Triple<String, ULong, FromPhone.File>>()
        val texts = mutableListOf<Pair<ULong, String>>()
        val cancelled = mutableListOf<ULong>()
        override fun ready() = ok
        override fun sendFile(pcId: String, transfer: ULong, head: FromPhone, fd: Int) {
            sent += Triple(pcId, transfer, head as FromPhone.File)
        }

        override fun sendText(pcId: String, transfer: ULong, text: String, sensitive: Boolean) {
            texts += transfer to text
        }

        override fun cancel(transfer: ULong) {
            cancelled += transfer
        }
    }

    private val port = FakePort()
    private val engine = TransferEngine(port) {}

    private fun files(vararg sources: Source?) =
        sources.mapIndexed { i, s -> NewItem("f$i", 10L, "text/plain", s) }

    private fun fail(why: TransferAnswer) = TransferState.Failed(why)

    @Test
    fun two_files_run_at_a_time_per_pc_and_the_next_starts_when_one_ends() {
        val s = List(3) { FakeSource() }
        val id = engine.addFiles("a", "Laptop", files(*s.toTypedArray()))
        assertEquals(listOf(0, 1), engine.batch(id)!!.items.filter { it.state == ItemState.Running }.map { it.index })
        assertEquals(listOf(1, 1, 0), s.map { it.detached })
        engine.onTransfer(port.sent[0].second, TransferState.Saved)
        assertEquals(ItemState.Running, engine.batch(id)!!.items[2].state)
        assertEquals(3, port.sent.size)
        assertEquals(listOf(1, 1, 1), s.map { it.detached })
    }

    @Test
    fun another_pc_has_its_own_two() {
        engine.addFiles("a", "A", files(FakeSource(), FakeSource(), FakeSource()))
        engine.addFiles("b", "B", files(FakeSource(), FakeSource()))
        assertEquals(4, port.sent.size)
        assertEquals(listOf("a", "a", "b", "b"), port.sent.map { it.first })
    }

    @Test
    fun a_descriptor_is_handed_over_exactly_once() {
        val s = FakeSource()
        val id = engine.addFiles("a", "A", files(s))
        engine.onTransfer(port.sent[0].second, TransferState.Failed(TransferAnswer.Failed))
        engine.closeAll()
        engine.cancel(id)
        assertEquals(1, s.detached)
        assertEquals(0, s.closed)
        // The same report twice changes nothing and sends nothing.
        engine.onTransfer(port.sent[0].second, TransferState.Saved)
        assertEquals(ItemState.Failed, engine.batch(id)!!.items[0].state)
        assertEquals(1, port.sent.size)
    }

    @Test
    fun the_head_says_which_file_of_how_many() {
        engine.addFiles("a", "A", files(FakeSource(), FakeSource()))
        val head = port.sent[1].third
        assertEquals(1u, head.index)
        assertEquals(2u, head.count)
        assertEquals(10uL, head.size)
        assertEquals("f1", head.name)
    }

    @Test
    fun cancel_closes_what_waits_and_stops_what_runs() {
        val s = List(4) { FakeSource() }
        val id = engine.addFiles("a", "A", files(*s.toTypedArray()))
        engine.cancel(id)
        assertEquals(port.sent.map { it.second }.toSet(), port.cancelled.toSet())
        assertEquals(listOf(1, 1, 0, 0), s.map { it.detached })
        assertEquals(listOf(0, 0, 1, 1), s.map { it.closed })
        assertEquals(listOf(ItemState.Running, ItemState.Running, ItemState.Cancelled, ItemState.Cancelled), engine.batch(id)!!.items.map { it.state })
        // The running ones end as cancelled and nothing new starts.
        port.cancelled.forEach { engine.onTransfer(it, TransferState.Cancelled) }
        assertTrue(engine.batch(id)!!.finished)
        assertEquals(2, port.sent.size)
    }

    @Test
    fun a_pc_that_goes_away_fails_what_waits_for_it_and_closes_it() {
        val s = List(3) { FakeSource() }
        val id = engine.addFiles("a", "Laptop", files(*s.toTypedArray()))
        engine.pcGone("a")
        assertEquals(1, s[2].closed)
        assertEquals(Failure.PcGone, engine.batch(id)!!.items[2].failure)
        // The two that ran report their own end.
        engine.onTransfer(port.sent[0].second, fail(TransferAnswer.Failed))
        assertEquals(2, port.sent.size)
    }

    @Test
    fun mixed_results_are_counted_and_each_failure_has_its_reason() {
        val id = engine.addFiles("a", "Laptop", files(FakeSource(), FakeSource(), FakeSource(), null))
        assertEquals(Failure.Unreadable, engine.batch(id)!!.items[3].failure)
        engine.onTransfer(port.sent[0].second, TransferState.Saved)
        engine.onTransfer(port.sent[1].second, fail(TransferAnswer.NoSpace))
        engine.onTransfer(port.sent[2].second, TransferState.Saved)
        val b = engine.batch(id)!!
        assertTrue(b.finished)
        assertEquals(2, b.saved)
        assertEquals(listOf(Failure.NoSpace, Failure.Unreadable), b.failed.map { it.failure })
        assertEquals("Laptop has no free space.", failureText(Failure.NoSpace, "Laptop"))
    }

    @Test
    fun only_the_failed_ones_are_sent_again_each_with_a_fresh_source() {
        val id = engine.addFiles("a", "A", files(FakeSource(), FakeSource()))
        engine.onTransfer(port.sent[0].second, TransferState.Saved)
        engine.onTransfer(port.sent[1].second, fail(TransferAnswer.Failed))
        val fresh = FakeSource()
        val saved = FakeSource()
        // Only item 1 failed: a source offered for item 0 is not used, and is closed.
        engine.requeue(id, mapOf(1 to fresh, 0 to saved))
        assertEquals(3, port.sent.size)
        assertEquals(1u, port.sent[2].third.index)
        assertEquals(1, fresh.detached)
        assertEquals(0, saved.detached)
        assertEquals(1, saved.closed)
        engine.onTransfer(port.sent[2].second, TransferState.Saved)
        assertEquals(2, engine.batch(id)!!.saved)
    }

    @Test
    fun a_source_for_an_unknown_batch_is_closed() {
        val s = FakeSource()
        engine.requeue(99, mapOf(0 to s))
        assertEquals(1, s.closed)
    }

    @Test
    fun a_link_that_cannot_be_built_fails_the_item_and_keeps_the_descriptor_closed() {
        port.ok = false
        val s = FakeSource()
        val id = engine.addFiles("a", "A", files(s))
        assertEquals(1, s.closed)
        assertEquals(0, s.detached)
        assertEquals(ItemState.Failed, engine.batch(id)!!.items[0].state)
        assertTrue(port.sent.isEmpty())
    }

    @Test
    fun a_text_goes_out_as_text_and_can_be_sent_again() {
        val id = engine.addText("a", "A", "hello", sensitive = true)
        assertEquals("hello", port.texts[0].second)
        assertTrue(engine.batch(id)!!.isText)
        engine.onTransfer(port.texts[0].first, fail(TransferAnswer.Failed))
        engine.retryText(id)
        assertEquals(2, port.texts.size)
        engine.onTransfer(port.texts[1].first, TransferState.Saved)
        assertEquals(1, engine.batch(id)!!.saved)
    }

    @Test
    fun progress_is_kept_per_file_and_summed() {
        val id = engine.addFiles("a", "A", files(FakeSource(), FakeSource()))
        engine.onTransfer(port.sent[0].second, TransferState.Running(4uL))
        engine.onTransfer(port.sent[1].second, TransferState.Saved)
        val b = engine.batch(id)!!
        assertEquals(14L, b.doneBytes)
        assertEquals(20L, b.totalBytes)
        assertFalse(b.finished)
    }

    @Test
    fun an_unknown_size_gives_no_total() {
        val id = engine.addFiles("a", "A", listOf(NewItem("p", null, "x/y", FakeSource())))
        assertNull(engine.batch(id)!!.totalBytes)
    }

    @Test
    fun a_finished_batch_can_be_forgotten_a_running_one_cannot() {
        val id = engine.addFiles("a", "A", files(FakeSource()))
        engine.forget(id)
        assertTrue(engine.batch(id) != null)
        engine.onTransfer(port.sent[0].second, TransferState.Saved)
        engine.forget(id)
        assertNull(engine.batch(id))
    }

    @Test
    fun retrying_a_cancelled_batch_sends_again() {
        val id = engine.addFiles("a", "A", files(FakeSource()))
        engine.cancel(id)
        engine.onTransfer(port.sent[0].second, fail(TransferAnswer.Failed))
        val again = FakeSource()
        engine.requeue(id, mapOf(0 to again))
        assertEquals(ItemState.Running, engine.batch(id)!!.items[0].state)
        assertFalse(engine.batch(id)!!.cancelled)
        assertEquals(2, port.sent.size)
        assertEquals(1, again.detached)
    }

    @Test
    fun retrying_a_cancelled_text_sends_again() {
        val id = engine.addText("a", "A", "hello", false)
        engine.cancel(id)
        engine.onTransfer(port.texts[0].first, fail(TransferAnswer.Failed))
        engine.retryText(id)
        assertEquals(2, port.texts.size)
    }

    @Test
    fun a_batch_is_forgotten_when_it_finishes_after_its_screen_is_gone() {
        val gone = mutableListOf<Long>()
        val e = TransferEngine(port, forgotten = { gone += it }) {}
        val id = e.addFiles("a", "A", files(FakeSource()))
        e.screenGone(id)
        assertTrue(gone.isEmpty())
        assertTrue(e.batch(id) != null)
        e.onTransfer(port.sent[0].second, TransferState.Saved)
        assertEquals(listOf(id), gone)
        assertNull(e.batch(id))
    }

    @Test
    fun a_finished_batch_is_forgotten_at_once_when_its_screen_is_gone() {
        val gone = mutableListOf<Long>()
        val e = TransferEngine(port, forgotten = { gone += it }) {}
        val id = e.addFiles("a", "A", files(FakeSource()))
        e.onTransfer(port.sent[0].second, TransferState.Saved)
        e.screenGone(id)
        assertEquals(listOf(id), gone)
        assertNull(e.batch(id))
    }
}
