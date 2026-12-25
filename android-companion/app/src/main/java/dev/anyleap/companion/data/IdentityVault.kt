package dev.anyleap.companion.data

import java.io.File
import javax.crypto.AEADBadTagException

interface KeyWrapper {
    fun wrap(plain: ByteArray): ByteArray
    fun unwrap(blob: ByteArray): ByteArray
}

class Identity(val cert: ByteArray, val key: ByteArray, val fingerprint: String)

/**
 * The phone's link identity. The certificate is stored as is, the private key only wrapped.
 * [generate] returns certificate and key (DER); it and [fingerprint] are Rust calls.
 */
class IdentityVault(
    private val dir: File,
    private val wrapper: KeyWrapper,
    private val generate: () -> Pair<ByteArray, ByteArray>,
    private val fingerprint: (ByteArray) -> String,
) {
    private val certFile = File(dir, "identity.cert")
    private val keyFile = File(dir, "identity.key.wrapped")

    @Synchronized
    fun loadOrCreate(): Identity = load() ?: create()

    private fun load(): Identity? {
        if (!certFile.exists() || !keyFile.exists()) return null
        val cert = certFile.readBytes()
        val key = try {
            wrapper.unwrap(keyFile.readBytes())
        } catch (e: AEADBadTagException) {
            // The wrapping key is gone for good: only a new identity (and pairing again) helps.
            // Any other failure may pass, so it propagates and the identity is kept.
            return null
        }
        return Identity(cert, key, fingerprint(cert))
    }

    private fun create(): Identity {
        val (cert, key) = generate()
        // Without a certificate the pair reads as absent, so a crash in between regenerates.
        certFile.delete()
        keyFile.writeAtomically(wrapper.wrap(key))
        certFile.writeAtomically(cert)
        return Identity(cert, key, fingerprint(cert))
    }
}
