package dev.anyleap.companion.shell

import dev.anyleap.companion.data.DirectEndpoint
import dev.anyleap.companion.data.unhex
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Socket
import java.security.MessageDigest
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLSocket
import javax.net.ssl.TrustManager
import javax.net.ssl.X509TrustManager

/** Connect and handshake timeouts of the direct connection (SPEC-52). */
private const val DIRECT_CONNECT_MS = 4_000
private const val DIRECT_HANDSHAKE_MS = 4_000

/**
 * The PC's direct media connection (SPEC-52): TLS 1.3 over TCP with `TCP_NODELAY`, pinned to the
 * certificate fingerprint of the PC and authenticated by its 32-byte single-use token. Neither
 * the endpoint, the token nor the certificate is ever logged.
 */
class DirectTls private constructor(private val socket: SSLSocket) {
    val input: InputStream get() = socket.inputStream
    val output: OutputStream get() = socket.outputStream

    fun close() {
        runCatching { socket.close() }
    }

    companion object {
        /** Connects and authenticates, or returns null; any failed attempt closes its socket. */
        fun connect(endpoint: DirectEndpoint): DirectTls? {
            val fingerprint = unhex(endpoint.fingerprint) ?: return null
            val token = unhex(endpoint.token) ?: return null
            var raw: Socket? = null
            var ssl: SSLSocket? = null
            try {
                val tcp = Socket()
                raw = tcp
                // The host was validated as a literal IP address, so this never resolves a name.
                val address = InetAddress.getByName(endpoint.host)
                tcp.connect(InetSocketAddress(address, endpoint.port.toInt()), DIRECT_CONNECT_MS)
                tcp.tcpNoDelay = true

                val context = SSLContext.getInstance("TLSv1.3")
                context.init(null, arrayOf<TrustManager>(PinnedTrust(fingerprint)), null)
                val wrapped = context.socketFactory.createSocket(
                    tcp,
                    endpoint.host,
                    endpoint.port.toInt(),
                    true,
                ) as SSLSocket
                ssl = wrapped
                wrapped.soTimeout = DIRECT_HANDSHAKE_MS
                val tls13 = wrapped.supportedProtocols.filter { it == "TLSv1.3" }
                if (tls13.isEmpty()) throw IOException("no tls13")
                wrapped.enabledProtocols = tls13.toTypedArray()
                wrapped.startHandshake()

                // Authentication: the raw 32-byte single-use token, right after the handshake.
                wrapped.outputStream.write(token)
                wrapped.outputStream.flush()

                // No timeout once the stream is open: a still screen sends nothing for a while.
                wrapped.soTimeout = 0
                raw = null
                return DirectTls(wrapped)
            } catch (e: Exception) {
                runCatching { ssl?.close() }
                runCatching { raw?.close() }
                return null
            }
        }
    }
}

/** Accepts only a server whose leaf certificate has SHA-256 [expected] (32 bytes). */
private class PinnedTrust(private val expected: ByteArray) : X509TrustManager {
    override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?) {
        val leaf = chain?.firstOrNull() ?: throw CertificateException("no certificate")
        val digest = MessageDigest.getInstance("SHA-256").digest(leaf.encoded)
        if (!MessageDigest.isEqual(digest, expected)) throw CertificateException("pinned certificate")
    }

    override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?) {
        throw CertificateException("client certificates are not accepted")
    }

    override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
}
