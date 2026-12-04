package dev.anyleap.companion.data

import java.io.File
import javax.crypto.AEADBadTagException
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

/** XOR stands in for AES: the bytes on disk differ from the plain key. `tag` plays the Keystore key. */
private class FakeWrapper(private val tag: Byte = 1) : KeyWrapper {
    override fun wrap(plain: ByteArray) = byteArrayOf(tag) + plain.map { (it.toInt() xor 0x5A).toByte() }
    override fun unwrap(blob: ByteArray): ByteArray {
        if (blob[0] != tag) throw AEADBadTagException()
        return blob.drop(1).map { (it.toInt() xor 0x5A).toByte() }.toByteArray()
    }
}

class IdentityVaultTest {
    @get:Rule val tmp = TemporaryFolder()
    private var generated = 0

    private fun vault(dir: File, wrapper: KeyWrapper = FakeWrapper()) = IdentityVault(
        dir, wrapper,
        generate = { generated++; "cert-$generated".toByteArray() to "PRIVATE-KEY-$generated".toByteArray() },
        fingerprint = { "fp-" + String(it) },
    )

    private fun anyFileContains(dir: File, needle: String) =
        dir.walk().filter { it.isFile }.any { String(it.readBytes(), Charsets.ISO_8859_1).contains(needle) }

    @Test
    fun vault_persists_identity_and_never_writes_plain_key() {
        val first = vault(tmp.root).loadOrCreate()
        val again = vault(tmp.root).loadOrCreate()
        assertEquals(1, generated)
        assertArrayEquals(first.cert, again.cert)
        assertArrayEquals(first.key, again.key)
        assertEquals("fp-cert-1", again.fingerprint)
        assertFalse(anyFileContains(tmp.root, "PRIVATE-KEY"))
    }

    @Test
    fun a_lost_wrapping_key_makes_a_new_identity() {
        vault(tmp.root, FakeWrapper(1)).loadOrCreate()
        val replaced = vault(tmp.root, FakeWrapper(2)).loadOrCreate()
        assertEquals("fp-cert-2", replaced.fingerprint)
    }

    @Test
    fun another_unwrap_failure_keeps_the_stored_identity() {
        vault(tmp.root).loadOrCreate()
        val broken = object : KeyWrapper by FakeWrapper() {
            override fun unwrap(blob: ByteArray): ByteArray = throw IllegalStateException("keystore busy")
        }
        assertThrows(IllegalStateException::class.java) { vault(tmp.root, broken).loadOrCreate() }
        assertEquals("fp-cert-1", vault(tmp.root).loadOrCreate().fingerprint)
    }
}
