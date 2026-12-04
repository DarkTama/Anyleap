package dev.anyleap.companion.ui.pair

import uniffi.anyleap_proto.LinkException
import uniffi.anyleap_proto.QrPairing

/** The phone link's UDP port, used when a typed address has none. */
const val LINK_PORT = 4181

private const val UPDATE = "Update AnyLeap on this phone and on the PC, then try again."

fun pairingError(error: LinkException, qr: Boolean): String = when (error) {
    is LinkException.Refused -> when (error.reason) {
        "bad_proof" ->
            if (qr) "This code has expired. Show a new code on your PC."
            else "Wrong or expired PIN. Check the code on your PC."
        "locked_out" -> "Too many wrong tries. Show a new code on your PC."
        "not_paired" -> "That PC is not waiting for a phone. On it, open Pair Device → Phone."
        else -> UPDATE
    }
    is LinkException.Unreachable -> "Can't reach that PC. Check that both are on the same network."
    is LinkException.FingerprintMismatch -> "This PC's identity does not match. Pairing stopped."
    is LinkException.Protocol -> UPDATE
}

/** A scanned code counts only if the Rust core accepts it; nothing else in it is used. */
fun scanned(text: String, parse: (String) -> QrPairing?): QrPairing? = parse(text)

fun canPair(hasTarget: Boolean, pin: String, busy: Boolean): Boolean = hasTarget && pin.length == 6 && !busy

/** Without an answer from the PC the code is still good; after a refusal it is not worth resending. */
fun canRescan(error: LinkException): Boolean =
    error is LinkException.Unreachable || error is LinkException.Protocol

/** `host` or `host:port`. */
fun parseAddress(input: String): Pair<String, Int>? {
    val text = input.trim()
    val host = text.substringBefore(':')
    val port = if (':' in text) text.substringAfter(':').toIntOrNull() ?: return null else LINK_PORT
    if (host.isEmpty() || host.any { it.isWhitespace() } || port !in 1..65535) return null
    return host to port
}
