package dev.anyleap.companion.data

import java.net.InetAddress
import java.net.ServerSocket
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec
import kotlin.concurrent.thread
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Test

class HelperProofTest {
    private val token = ByteArray(32) { it.toByte() }
    private val app = ByteArray(32) { 1 }
    private val helper = ByteArray(32) { 2 }

    @Test
    fun proof_is_hmac_sha256_over_context_role_port_and_both_nonces() {
        val message = "AnyLeap helper sign-in v1".toByteArray() + byteArrayOf(1) +
            byteArrayOf(0, 0, 0x9c.toByte(), 0x40) + app + helper
        val expected = Mac.getInstance("HmacSHA256").run {
            init(SecretKeySpec(token, "HmacSHA256"))
            doFinal(message)
        }
        assertArrayEquals(expected, proof(token, Role.Helper, 40000, app, helper))
    }

    @Test
    fun every_input_changes_the_proof() {
        val base = proof(token, Role.App, 40000, app, helper).toList()
        assertEquals(32, base.size)
        for (other in listOf(
            proof(ByteArray(32), Role.App, 40000, app, helper),
            proof(token, Role.Helper, 40000, app, helper),
            proof(token, Role.App, 40001, app, helper),
            proof(token, Role.App, 40000, helper, helper),
            proof(token, Role.App, 40000, app, app),
        )) assertFalse(base == other.toList())
    }

    /** A listener on the helper's port that cannot prove it knows the token. */
    private fun impostor(reply: String?): Pair<Int, LinkedBlockingQueue<String>> {
        val server = ServerSocket(0, 1, InetAddress.getByName("127.0.0.1"))
        val heard = LinkedBlockingQueue<String>()
        thread(isDaemon = true) {
            server.use { it.accept() }.use { socket ->
                val lines = socket.inputStream.bufferedReader()
                heard.add(lines.readLine() ?: "")
                if (reply != null) {
                    socket.outputStream.write("$reply\n".toByteArray())
                    socket.outputStream.flush()
                }
                socket.soTimeout = 2000
                while (true) heard.add(runCatching { lines.readLine() }.getOrNull() ?: break)
                heard.add("<closed>")
            }
        }
        return server.localPort to heard
    }

    @Test
    fun no_proof_goes_to_a_listener_that_cannot_prove_itself() {
        val wrong = "ab".repeat(32)
        val (port, heard) = impostor("HELPER $wrong $wrong")
        assertNull(HelperSession(port, token).ask(HelperWord.Ping))
        val hello = heard.poll(3, TimeUnit.SECONDS)!!
        assertEquals("HELLO ", hello.take(6))
        assertEquals("<closed>", heard.poll(3, TimeUnit.SECONDS))
    }

    @Test
    fun a_silent_listener_is_given_up_on_within_the_sign_in_time() {
        val (port, _) = impostor(null)
        val before = System.nanoTime()
        assertNull(HelperSession(port, token, signInMs = 300).ask(HelperWord.Ping))
        assert(System.nanoTime() - before < 2_000_000_000L)
    }

    @Test
    fun nothing_listening_is_no_answer() {
        val port = ServerSocket(0).use { it.localPort }
        assertNull(HelperSession(port, token).ask(HelperWord.Ping))
    }
}
