package dev.anyleap.companion.data

import java.math.BigInteger
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.interfaces.RSAPublicKey
import java.util.Base64

private const val MODULUS_BYTES = 256

/** The fixed name the key has in Android's list of paired devices. */
private const val NAME = "AnyLeap@phone"

/**
 * [key] in the text form `adbd` stores (`libcrypto_utils`, `android_pubkey.cpp`, Apache-2.0):
 * the modulus size in words, n0inv, the modulus, R² mod n and the exponent, little-endian, in
 * base64. Made here from public values only: `ring` cannot compute it.
 */
fun adbPublicKey(key: RSAPublicKey): String {
    val n = key.modulus
    require(n.bitLength() == MODULUS_BYTES * 8) { "an RSA 2048 key is needed" }
    val word = BigInteger.ONE.shiftLeft(32)
    val out = ByteBuffer.allocate(3 * 4 + 2 * MODULUS_BYTES).order(ByteOrder.LITTLE_ENDIAN)
    out.putInt(MODULUS_BYTES / 4)
    out.putInt((word - n.mod(word).modInverse(word)).toInt())
    out.put(n.littleEndian())
    out.put(BigInteger.ONE.shiftLeft(2 * MODULUS_BYTES * 8).mod(n).littleEndian())
    out.putInt(key.publicExponent.toInt())
    return Base64.getEncoder().encodeToString(out.array()) + " " + NAME
}

private fun BigInteger.littleEndian(): ByteArray {
    val big = toByteArray() // big-endian, maybe with a sign byte
    return ByteArray(MODULUS_BYTES) { if (it < big.size) big[big.size - 1 - it] else 0 }
}
