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

/**
 * The scanner between a code and the pairing it asks for. It reports every code it sees, so
 * nothing changes while one waits for the user. [last] keeps a code in view from being read again.
 */
data class Scan(val last: String = "", val pending: QrPairing? = null) {
    fun read(text: String, busy: Boolean, parse: (String) -> QrPairing?): Scan =
        if (busy || pending != null || text == last) this else Scan(text, scanned(text, parse))

    /** The pairing to start, if one was waiting. */
    fun confirm(): Pair<Scan, QrPairing?> = copy(pending = null) to pending

    fun cancel(): Scan = copy(pending = null)

    /** After a pause: the last code may be read again. */
    fun rearm(): Scan = if (pending == null) copy(last = "") else this
}

/** Text from a QR code, anyone's: one line, no control or formatting characters, at most [max]. */
private fun plain(text: String, max: Int): String {
    val hidden = setOf(
        CharCategory.CONTROL, CharCategory.FORMAT, CharCategory.LINE_SEPARATOR, CharCategory.PARAGRAPH_SEPARATOR,
    )
    val line = text.map { if (it.category in hidden) ' ' else it }.joinToString("")
        .split(' ').filter { it.isNotBlank() }.joinToString(" ")
    val cut = line.take(max)
    return if (cut.lastOrNull()?.isHighSurrogate() == true) cut.dropLast(1) else cut
}

/** Break points after the hyphens only, so a long code never splits inside a group. */
fun wrappableCode(code: String): String = code.replace("-", "-\u200B")

fun confirmTitle(name: String): String = "Pair with ${plain(name, 40).ifEmpty { "this PC" }}?"

fun confirmText(hosts: List<String>, port: UShort, code: String): String {
    val shown = hosts.take(3).joinToString(", ") { plain(it, 64) }
    val more = if (hosts.size > 3) " and ${hosts.size - 3} more" else ""
    return "$shown$more, port $port\n\nCheck that your PC shows\n${wrappableCode(code)}"
}
