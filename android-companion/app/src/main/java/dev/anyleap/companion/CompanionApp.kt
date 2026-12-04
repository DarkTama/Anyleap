package dev.anyleap.companion

import android.app.Application
import dev.anyleap.companion.data.IdentityVault
import dev.anyleap.companion.data.PairedPcStore
import dev.anyleap.companion.platform.KeystoreKeyWrapper
import dev.anyleap.companion.platform.Link
import java.io.File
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
    val link by lazy { Link(this, identityVault, pcStore) }
}
