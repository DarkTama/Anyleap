package dev.anyleap.companion.data

import java.net.InetAddress
import org.json.JSONObject
import uniffi.anyleap_proto.DirectPeer
import uniffi.anyleap_proto.DirectTarget
import uniffi.anyleap_proto.InputAction
import uniffi.anyleap_proto.InputPanel
import uniffi.anyleap_proto.InputPoint
import uniffi.anyleap_proto.ScreenInput

/*
 * The direct Helper media channel of a PC (SPEC-52). The Companion hands the Helper an endpoint
 * made of the PC's connected address, certificate fingerprint and single-use token; the Helper
 * checks every field before it connects. Nothing of an endpoint is ever logged.
 */

/** The 4-byte body that answers a `PhoneSound` request served directly (`DIRC`, `audio.rs`). */
const val DIRECT_MEDIA_MAGIC = 0x44495243
val DIRECT_MEDIA_MAGIC_BYTES = byteArrayOf(0x44, 0x49, 0x52, 0x43)

/** Mime types that tell the PC its media arrives on the direct TLS stream (SPEC-52). */
const val DIRECT_VIDEO_MIME = "video/h264;direct"
const val DIRECT_CONTROL_MIME = "video/h264;control;direct"

/** Helper loopback words of the direct channel (SPEC-52 §3.3). */
const val DIRECT_SOUND_WORD = "DIRECT_SOUND"
const val DIRECT_MIRROR_AUDIO_WORD = "DIRECT_MIRROR_AUDIO"
const val DIRECT_MIRROR_WORD = "DIRECT_MIRROR"
const val DIRECT_FLEX_WORD = "DIRECT_FLEX"

/** What the Helper answers when its direct connection could not be made: fall back to QUIC. */
const val DIRECT_FAIL = "DIRECT_FAIL"

/** Of one input's JSON: the same limit as `MAX_INPUT` in `video.rs`. */
const val MAX_DIRECT_INPUT = 32 * 1024

/** A validated direct endpoint: a literal private/link-local address, port, pin and token. */
data class DirectEndpoint(
    val host: String,
    val port: UShort,
    val fingerprint: String,
    val token: String,
) {
    /** The Helper's loopback command line. */
    fun line(word: String, rest: String = ""): String = buildString {
        append(word).append(' ').append(host).append(' ').append(port).append(' ')
        append(fingerprint).append(' ').append(token)
        if (rest.isNotEmpty()) append(' ').append(rest)
    }
}

/** What a direct Helper command carries: the endpoint and whatever words follow it. */
data class DirectCommand(val endpoint: DirectEndpoint, val rest: String)

private fun isLowerHex64(text: String): Boolean =
    text.length == 64 && text.all { it in '0'..'9' || it in 'a'..'f' }

private fun parseIpv4(host: String): ByteArray? {
    val parts = host.split('.')
    if (parts.size != 4) return null
    val bytes = ByteArray(4)
    for (i in parts.indices) {
        val part = parts[i]
        if (part.isEmpty() || part.length > 3 || !part.all { it in '0'..'9' }) return null
        // No leading zeros: 010 might be read as octal elsewhere.
        if (part.length > 1 && part[0] == '0') return null
        val value = part.toIntOrNull() ?: return null
        if (value !in 0..255) return null
        bytes[i] = value.toByte()
    }
    return bytes
}

private fun parseIpv6(host: String): ByteArray? {
    if (':' !in host || '%' in host || host.startsWith('[')) return null
    if (!host.all { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' || it == ':' || it == '.' }) return null
    // A literal with ':' is never looked up: getByName parses it as an address, no DNS.
    val address = try {
        InetAddress.getByName(host)
    } catch (e: Exception) {
        return null
    }
    return address.address.takeIf { it.size == 16 }
}

private fun parseLiteralAddress(host: String): ByteArray? =
    if ('.' in host && ':' !in host) parseIpv4(host) else parseIpv6(host)

/** Literal private (`10/8`, `172.16/12`, `192.168/16`, `fc00::/7`) or link-local addresses. */
private fun isPrivateOrLinkLocal(bytes: ByteArray): Boolean {
    if (bytes.size == 4) {
        val a = bytes[0].toInt() and 0xff
        val b = bytes[1].toInt() and 0xff
        return a == 10 ||
            (a == 172 && b in 16..31) ||
            (a == 192 && b == 168) ||
            (a == 169 && b == 254)
    }
    if (bytes.size == 16) {
        val a = bytes[0].toInt() and 0xff
        val b = bytes[1].toInt() and 0xff
        return (a and 0xfe) == 0xfc || (a == 0xfe && (b and 0xc0) == 0x80)
    }
    return false
}

/**
 * Validates the fields of a direct endpoint. Only a literal private or link-local IP address is
 * accepted: never a hostname (no DNS is ever tried), loopback, `0.0.0.0`, multicast or a public
 * address. Both [fingerprint] and [token] are 64 lowercase hex digits (32 bytes).
 */
fun parseDirectEndpoint(host: String, port: String, fingerprint: String, token: String): DirectEndpoint? {
    if (host.isEmpty()) return null
    val bytes = parseLiteralAddress(host) ?: return null
    if (!isPrivateOrLinkLocal(bytes)) return null
    if (port.isEmpty() || port.length > 5 || !port.all { it in '0'..'9' }) return null
    val number = port.toIntOrNull() ?: return null
    if (number !in 1..65535) return null
    if (!isLowerHex64(fingerprint) || !isLowerHex64(token)) return null
    return DirectEndpoint(host, number.toUShort(), fingerprint, token)
}

/** The endpoint of [target] for [peer], validated the same way the Helper will validate it. */
fun directEndpoint(target: DirectTarget?, peer: DirectPeer?): DirectEndpoint? {
    if (target == null || peer == null) return null
    return parseDirectEndpoint(peer.host, target.port.toString(), peer.fingerprint, target.token)
}

/**
 * Parses a Helper loopback direct command line `<word> <host> <port> <fp> <token> [rest...]`.
 * Returns null for any other word or an invalid endpoint.
 */
fun parseDirectCommand(line: String, word: String): DirectCommand? {
    val parts = line.split(' ', limit = 6)
    if (parts.size < 5 || parts[0] != word) return null
    val rest = if (parts.size == 6) parts[5] else ""
    if (parts.size == 6 && rest.isEmpty()) return null
    if ((word == DIRECT_SOUND_WORD || word == DIRECT_MIRROR_AUDIO_WORD) && rest.isNotEmpty()) return null
    val endpoint = parseDirectEndpoint(parts[1], parts[2], parts[3], parts[4]) ?: return null
    return DirectCommand(endpoint, rest)
}

private fun JSONObject.number(name: String): Long? {
    if (!has(name)) return null
    val value = opt(name)
    val long = when (value) {
        is Int -> return value.takeIf { it >= 0 }?.toLong()
        is Long -> value
        is Number -> {
            val double = value.toDouble()
            if (double < 0 || double > 0xFFFF_FFFFL || double != Math.floor(double)) return null
            double.toLong()
        }
        else -> return null
    }
    return long.takeIf { it in 0..0xFFFF_FFFFL }
}

private fun JSONObject.uint(name: String): UInt? = number(name)?.toUInt()

private fun JSONObject.flag(name: String): Boolean? = if (has(name)) opt(name) as? Boolean else null

private fun JSONObject.text(name: String): String? = if (has(name)) opt(name) as? String else null

private fun JSONObject.decimal(name: String): Float? = (if (has(name)) opt(name) as? Number else null)?.toFloat()

private fun JSONObject.action(name: String): InputAction? = when (text(name)) {
    "down" -> InputAction.DOWN
    "up" -> InputAction.UP
    "move" -> InputAction.MOVE
    "hover" -> InputAction.HOVER
    else -> null
}

private fun JSONObject.point(name: String): InputPoint? {
    val at = optJSONObject(name) ?: return null
    return InputPoint(
        at.uint("x") ?: return null,
        at.uint("y") ?: return null,
        at.uint("w") ?: return null,
        at.uint("h") ?: return null,
    )
}

/**
 * The `ScreenInput` of one JSON body sent over the direct TLS stream (`video.rs`). Unknown or
 * malformed input becomes `Other`, exactly as the PC's `serde` does; nothing is logged.
 */
fun parseDirectInput(json: String): ScreenInput = try {
    val o = JSONObject(json)
    when (o.text("kind")) {
        "touch" -> ScreenInput.Touch(
            o.uint("finger") ?: return ScreenInput.Other,
            o.action("action") ?: return ScreenInput.Other,
            o.point("at") ?: return ScreenInput.Other,
            o.uint("pressure") ?: return ScreenInput.Other,
        )
        "mouse" -> ScreenInput.Mouse(
            o.action("action") ?: return ScreenInput.Other,
            o.uint("button") ?: return ScreenInput.Other,
            o.uint("buttons") ?: return ScreenInput.Other,
            o.point("at") ?: return ScreenInput.Other,
        )
        "wheel" -> ScreenInput.Wheel(
            o.point("at") ?: return ScreenInput.Other,
            o.decimal("dx") ?: return ScreenInput.Other,
            o.decimal("dy") ?: return ScreenInput.Other,
            o.uint("buttons") ?: return ScreenInput.Other,
        )
        "back" -> ScreenInput.Back(o.flag("down") ?: return ScreenInput.Other)
        "key" -> ScreenInput.Key(
            o.flag("down") ?: return ScreenInput.Other,
            o.uint("code") ?: return ScreenInput.Other,
            o.uint("repeat") ?: return ScreenInput.Other,
            o.uint("meta") ?: return ScreenInput.Other,
        )
        "text" -> ScreenInput.Text(o.text("text") ?: return ScreenInput.Other)
        "panel" -> ScreenInput.Panel(
            when (o.text("what")) {
                "notifications" -> InputPanel.NOTIFICATIONS
                "rotate" -> InputPanel.ROTATE
                else -> return ScreenInput.Other
            },
        )
        "screen" -> ScreenInput.Screen(o.flag("on") ?: return ScreenInput.Other)
        "resize" -> ScreenInput.Resize(
            o.uint("width") ?: return ScreenInput.Other,
            o.uint("height") ?: return ScreenInput.Other,
        )
        "lift" -> ScreenInput.Lift
        "held" -> ScreenInput.Held
        else -> ScreenInput.Other
    }
} catch (e: Exception) {
    ScreenInput.Other
}
