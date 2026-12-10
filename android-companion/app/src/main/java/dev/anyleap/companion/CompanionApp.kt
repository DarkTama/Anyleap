package dev.anyleap.companion

import android.app.Application
import dev.anyleap.companion.data.IdentityVault
import dev.anyleap.companion.data.PairedPcStore
import dev.anyleap.companion.platform.CompanionNotificationListener
import dev.anyleap.companion.platform.DebugView
import dev.anyleap.companion.platform.KeystoreKeyWrapper
import dev.anyleap.companion.platform.Link
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.launch
import uniffi.anyleap_proto.certFingerprint
import uniffi.anyleap_proto.generateIdentity

/** Holds the one instance of each store. */
class CompanionApp : Application() {
    val identityVault by lazy {
        IdentityVault(
            filesDir,
            KeystoreKeyWrapper(),
            generate = { generateIdentity().let { it.certDer to it.keyDer } },
            fingerprint = ::certFingerprint,
        )
    }
    val pcStore by lazy { PairedPcStore(File(filesDir, "pcs.json")) }
    /** PCs removed while unreachable that still have to be told. */
    val unpairStore by lazy { PairedPcStore(File(filesDir, "unpairs.json")) }
    val link by lazy { Link(this, identityVault, pcStore, unpairStore) }

    /** A PC to stay linked to, or one still to be told it was removed. */
    val hasLinkWork get() = pcStore.list().isNotEmpty() || unpairStore.list().isNotEmpty()

    /** Set by the notification listener: the system's debugging notice is up. */
    val adbNotice = MutableStateFlow(false)

    /** Set by the link service's monitor; the UI reads it. */
    val debug = MutableStateFlow(DebugView())

    override fun onCreate() {
        super.onCreate()
        // One reader, off the main thread: bursts collapse and the newest set is sent last.
        CoroutineScope(Dispatchers.IO).launch {
            CompanionNotificationListener.changes.filter { it > 0 }.collect {
                CompanionNotificationListener.snapshot()?.let(link::setNotifications)
            }
        }
    }
}
