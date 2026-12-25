package dev.anyleap.companion.data

import uniffi.anyleap_proto.FromPhone
import uniffi.anyleap_proto.TransferAnswer
import uniffi.anyleap_proto.TransferState

/** A file the app may read once: [detach] hands it to Rust, which then owns and closes it. */
interface Source {
    /** The raw descriptor. Called at most once; afterwards [close] does nothing. */
    fun detach(): Int

    /** Closes what was not handed over. Safe to call more than once. */
    fun close()
}

/** What the engine needs from the link. All calls come from the engine's one thread. */
interface TransferPort {
    /** Builds the link if it is not built yet; `false` when it cannot be. Called before a descriptor is detached. */
    fun ready(): Boolean

    fun sendFile(pcId: String, transfer: ULong, head: FromPhone, fd: Int)

    fun sendText(pcId: String, transfer: ULong, text: String, sensitive: Boolean)

    fun cancel(transfer: ULong)
}

enum class ItemState { Queued, Running, Saved, Failed, Cancelled }

/** Why an item did not arrive. */
enum class Failure { NoSpace, Refused, Lost, Unreadable, PcGone }

data class Item(
    val index: Int,
    val name: String,
    val size: Long?,
    val state: ItemState,
    val failure: Failure? = null,
    val done: Long = 0,
)

data class Batch(
    val id: Long,
    val pcId: String,
    val pcName: String,
    val isText: Boolean,
    val items: List<Item>,
    /** The user cancelled it: whatever was still waiting is gone. */
    val cancelled: Boolean = false,
) {
    val finished get() = items.none { it.state == ItemState.Queued || it.state == ItemState.Running }
    val saved get() = items.count { it.state == ItemState.Saved }
    val failed get() = items.filter { it.state == ItemState.Failed }
    val doneBytes get() = items.sumOf { if (it.state == ItemState.Saved) it.size ?: 0 else it.done }
    val totalBytes: Long? get() = items.map { it.size }.takeIf { s -> s.all { it != null } }?.sumOf { it!! }
}

/** What the caller hands over for one file: opened already, or `null` when it could not be. */
class NewItem(val name: String, val size: Long?, val mime: String, val source: Source?)

/**
 * The queue of transfers: at most [perPc] running per PC, one batch per share. Not thread-safe:
 * the caller runs every call on one thread. Descriptors are detached when an item starts and
 * closed when it will not.
 */
class TransferEngine(
    private val port: TransferPort,
    private val perPc: Int = 2,
    /** A batch was dropped because it finished after its screen was gone. */
    private val forgotten: (Long) -> Unit = {},
    private val changed: (Batch) -> Unit,
) {
    private class Slot(val batch: Long, val index: Int)

    private class Pending(val mime: String, var source: Source?, val text: String?, val sensitive: Boolean)

    private val batches = LinkedHashMap<Long, Batch>()
    private val pending = HashMap<Pair<Long, Int>, Pending>()
    private val running = HashMap<ULong, Slot>()
    private val orphans = HashSet<Long>()
    private var nextTransfer = 1uL
    private var nextBatch = 1L

    fun batch(id: Long): Batch? = batches[id]

    /** A batch of files. An item without a source is listed as not sent. */
    fun addFiles(pcId: String, pcName: String, files: List<NewItem>): Long {
        val id = nextBatch++
        val items = files.mapIndexed { i, f ->
            pending[id to i] = Pending(f.mime, f.source, null, false)
            if (f.source == null) {
                Item(i, f.name, f.size, ItemState.Failed, Failure.Unreadable)
            } else {
                Item(i, f.name, f.size, ItemState.Queued)
            }
        }
        publish(Batch(id, pcId, pcName, false, items))
        pump(pcId)
        sweep()
        return id
    }

    fun addText(pcId: String, pcName: String, text: String, sensitive: Boolean): Long {
        val id = nextBatch++
        pending[id to 0] = Pending("text/plain", null, text, sensitive)
        publish(Batch(id, pcId, pcName, true, listOf(Item(0, "", text.toByteArray().size.toLong(), ItemState.Queued))))
        pump(pcId)
        return id
    }

    /** The link reported how a transfer is going. */
    fun onTransfer(transfer: ULong, state: TransferState) {
        val slot = running[transfer] ?: return
        val b = batches[slot.batch] ?: return
        when (state) {
            is TransferState.Waiting -> {}
            is TransferState.Running -> set(b, slot.index) { it.copy(done = state.done.toLong()) }
            is TransferState.Saved -> end(transfer, slot, ItemState.Saved, null)
            is TransferState.Cancelled -> end(transfer, slot, ItemState.Cancelled, null)
            is TransferState.Failed -> end(transfer, slot, ItemState.Failed, failureOf(state.why))
        }
    }

    /** The user cancelled: what waits is dropped and closed, what runs is stopped. */
    fun cancel(batchId: Long) {
        val b = batches[batchId] ?: return
        publish(b.copy(cancelled = true))
        for (item in b.items) {
            if (item.state == ItemState.Queued) {
                drop(b.id, item.index)
                set(batches[b.id]!!, item.index) { it.copy(state = ItemState.Cancelled) }
            }
        }
        running.filterValues { it.batch == batchId }.keys.forEach(port::cancel)
        sweep()
    }

    /** The PC is no longer there: what waits for it fails, what runs ends by itself. */
    fun pcGone(pcId: String) {
        for (b in batches.values.filter { it.pcId == pcId }) {
            for (item in b.items.filter { it.state == ItemState.Queued }) {
                drop(b.id, item.index)
                set(batches[b.id]!!, item.index) { it.copy(state = ItemState.Failed, failure = Failure.PcGone) }
            }
        }
        sweep()
    }

    /** Puts the failed items of [batchId] in the queue again, each with a freshly opened source. */
    fun requeue(batchId: Long, reopened: Map<Int, Source>) {
        val b = batches[batchId]
        if (b == null) {
            reopened.values.forEach(Source::close)
            return
        }
        for ((index, source) in reopened) {
            val item = b.items.getOrNull(index)
            if (item?.state != ItemState.Failed || pending[batchId to index] == null) {
                source.close()
                continue
            }
            pending[batchId to index]!!.source = source
            // Trying again undoes a cancel; without this the queue skips the batch for ever.
            batches[batchId]?.takeIf { it.cancelled }?.let { publish(it.copy(cancelled = false)) }
            set(batches[batchId]!!, index) { it.copy(state = ItemState.Queued, failure = null, done = 0) }
        }
        pump(b.pcId)
    }

    /** Text can be sent again; a file only with a freshly opened source (see [requeue]). */
    fun retryText(batchId: Long) {
        val b = batches[batchId] ?: return
        if (!b.isText || b.items[0].state != ItemState.Failed) return
        if (b.cancelled) publish(b.copy(cancelled = false))
        set(batches[batchId]!!, 0) { it.copy(state = ItemState.Queued, failure = null, done = 0) }
        pump(b.pcId)
    }

    /** The screen that showed this batch is gone: forget the batch now, or when it finishes. */
    fun screenGone(batchId: Long) {
        orphans += batchId
        sweep()
    }

    private fun sweep() {
        for (id in orphans.toList()) {
            val b = batches[id]
            if (b == null) {
                orphans -= id
            } else if (b.finished) {
                orphans -= id
                forget(id)
                forgotten(id)
            }
        }
    }

    /** Forgets a finished batch. */
    fun forget(batchId: Long) {
        val b = batches[batchId] ?: return
        if (!b.finished) return
        batches.remove(batchId)
        b.items.forEach {
            drop(batchId, it.index)
            pending.remove(batchId to it.index)
        }
    }

    /** Closes every descriptor still held: the process is going away or the service stops. */
    fun closeAll() {
        pending.values.forEach {
            it.source?.close()
            it.source = null
        }
    }

    private fun pump(pcId: String) {
        var busy = running.values.count { batches[it.batch]?.pcId == pcId }
        for (b in batches.values.toList().filter { it.pcId == pcId && !it.cancelled }) {
            for (item in b.items.filter { it.state == ItemState.Queued }) {
                if (busy >= perPc) return
                if (start(batches[b.id]!!, item)) busy++
            }
        }
    }

    /** `true` when the item is now running. */
    private fun start(b: Batch, item: Item): Boolean {
        val p = pending[b.id to item.index] ?: return false
        if (p.text == null && p.source == null) return false
        if (!port.ready()) {
            drop(b.id, item.index)
            set(b, item.index) { it.copy(state = ItemState.Failed, failure = Failure.Lost) }
            return false
        }
        val transfer = nextTransfer++
        running[transfer] = Slot(b.id, item.index)
        set(b, item.index) { it.copy(state = ItemState.Running) }
        if (p.text != null) {
            port.sendText(b.pcId, transfer, p.text, p.sensitive)
        } else {
            // Detached exactly once: Rust owns it from the call on, whatever the outcome.
            val fd = p.source!!.detach()
            p.source = null
            val head = FromPhone.File(
                b.id.toULong(), item.index.toUInt(), b.items.size.toUInt(), item.name, p.mime, item.size?.toULong(),
            )
            port.sendFile(b.pcId, transfer, head, fd)
        }
        return true
    }

    private fun end(transfer: ULong, slot: Slot, state: ItemState, failure: Failure?) {
        running.remove(transfer)
        val b = batches[slot.batch] ?: return
        set(b, slot.index) { it.copy(state = state, failure = failure) }
        pump(b.pcId)
        sweep()
    }

    /** Closes the source if it is still ours; the entry stays, so the item can be sent again. */
    private fun drop(batch: Long, index: Int) {
        pending[batch to index]?.let {
            it.source?.close()
            it.source = null
        }
    }

    private fun set(b: Batch, index: Int, change: (Item) -> Item) {
        publish(b.copy(items = b.items.map { if (it.index == index) change(it) else it }))
    }

    private fun publish(b: Batch) {
        batches[b.id] = b
        changed(b)
    }
}

fun failureOf(why: TransferAnswer): Failure = when (why) {
    is TransferAnswer.NoSpace -> Failure.NoSpace
    is TransferAnswer.NotAllowed -> Failure.Refused
    else -> Failure.Lost
}

/** The sentence under a failed file. [pc] is the PC's name as the phone stored it. */
fun failureText(failure: Failure?, pc: String): String = when (failure) {
    Failure.NoSpace -> "$pc has no free space."
    Failure.Refused -> "$pc did not accept it."
    Failure.Unreadable -> "It could not be read."
    Failure.PcGone -> "$pc went away before it was sent."
    Failure.Lost, null -> "It did not arrive."
}
