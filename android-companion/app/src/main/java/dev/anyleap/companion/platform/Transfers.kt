package dev.anyleap.companion.platform

import android.content.Context
import android.os.ParcelFileDescriptor
import dev.anyleap.companion.data.Batch
import dev.anyleap.companion.data.ItemState
import dev.anyleap.companion.data.NewItem
import dev.anyleap.companion.data.Source
import dev.anyleap.companion.data.TransferEngine
import dev.anyleap.companion.data.TransferPort
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.anyleap_proto.TransferState

/** A descriptor from another app: [detach] hands it to Rust, [close] closes it if that did not happen. */
class PfdSource(private val pfd: ParcelFileDescriptor) : Source {
    private var detached = false

    @Synchronized
    override fun detach(): Int {
        check(!detached) { "descriptor already handed over" }
        detached = true
        return pfd.detachFd()
    }

    @Synchronized
    override fun close() {
        if (!detached) runCatching { pfd.close() }
    }
}

/**
 * The transfers of this process, outside any activity: a share goes on when its screen is gone.
 * Everything runs on one thread; the link's thread only hands reports over.
 */
class Transfers(
    context: Context,
    port: TransferPort,
    /** The PCs that can take a transfer now; one that drops out fails what waits for it. */
    ready: StateFlow<Set<String>>,
    /** Whether an activity of this app is on screen. */
    private val visible: () -> Boolean,
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO.limitedParallelism(1))
    private val notifier = TransferNotifier(context)
    private val mutableBatches = MutableStateFlow<Map<Long, Batch>>(emptyMap())

    val batches: StateFlow<Map<Long, Batch>> = mutableBatches

    /** Reopens one file of a batch from its uri. Only while the share screen lives: its grant ends with it. */
    private val reopeners = java.util.concurrent.ConcurrentHashMap<Long, (Int) -> Source?>()

    private val engine = TransferEngine(port, forgotten = { id -> mutableBatches.update { it - id } }) { batch ->
        mutableBatches.update { it + (batch.id to batch) }
        notifier.show(batch, visible())
    }

    init {
        scope.launch {
            var before = emptySet<String>()
            ready.collect { now ->
                (before - now).forEach(engine::pcGone)
                before = now
            }
        }
    }

    /** Called on a link thread: only hands over. */
    fun onTransfer(transfer: ULong, state: TransferState) {
        scope.launch { engine.onTransfer(transfer, state) }
    }

    suspend fun shareFiles(pcId: String, pcName: String, files: List<NewItem>, reopen: ((Int) -> Source?)?): Long =
        withContext(scope.coroutineContext) {
            val id = engine.addFiles(pcId, pcName, files)
            if (reopen != null) reopeners[id] = reopen
            id
        }

    suspend fun shareText(pcId: String, pcName: String, text: String, sensitive: Boolean): Long =
        withContext(scope.coroutineContext) { engine.addText(pcId, pcName, text, sensitive) }

    fun cancel(batchId: Long) {
        scope.launch { engine.cancel(batchId) }
    }

    /** Whether the failed files of this batch can be opened again. */
    fun canRetry(batch: Batch): Boolean = batch.isText || reopeners.containsKey(batch.id)

    /** Sends the failed ones again. Each file is opened afresh: a descriptor that was read is never reused. */
    fun retry(batchId: Long) {
        scope.launch {
            val batch = engine.batch(batchId) ?: return@launch
            if (batch.isText) return@launch engine.retryText(batchId)
            val reopen = reopeners[batchId] ?: return@launch
            // A slow provider must not hold up the other transfers.
            val opened = withContext(Dispatchers.IO) {
                batch.items.filter { it.state == ItemState.Failed }
                    .mapNotNull { item -> reopen(item.index)?.let { item.index to it } }.toMap()
            }
            engine.requeue(batchId, opened)
        }
    }

    /**
     * The screen of this batch is gone: its grant ended, so nothing can be opened again, and the
     * batch is forgotten as soon as it is finished. Safe to call before or after the hand-over.
     */
    fun screenGone(batchId: Long) {
        scope.launch {
            reopeners.remove(batchId)
            engine.screenGone(batchId)
        }
    }

    fun forget(batchId: Long) {
        scope.launch {
            engine.forget(batchId)
            mutableBatches.update { it - batchId }
        }
    }
}
