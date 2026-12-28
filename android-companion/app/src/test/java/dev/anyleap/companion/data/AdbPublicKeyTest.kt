package dev.anyleap.companion.data

import java.math.BigInteger
import java.security.KeyFactory
import java.security.interfaces.RSAPublicKey
import java.security.spec.RSAPublicKeySpec
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test

class AdbPublicKeyTest {
    private fun key(modulus: BigInteger) = KeyFactory.getInstance("RSA")
        .generatePublic(RSAPublicKeySpec(modulus, BigInteger.valueOf(65537))) as RSAPublicKey

    @Test
    fun `the key is written in adb's own form`() {
        // A throwaway modulus; the text comes from the form a real adbd accepted.
        val modulus = BigInteger(
            "AD64443C0DD87DDD8BBF4BC51B159121A6F6AC95702C864883E12AF40A5AB70C41AD2200E619F9D97B83F563DDE8A36B" +
            "CC7A0778C0EC60E962BD576DF79AE477D6824C3BF60B02970ACF5A1F533E9E1C28BD6F65269BBD6C8880DB8AE43C7E9D" +
            "3AC9D5FEE9EA24A3DE0572846356641F1F7B5F05A7EBDBADE6D1CD1C4F6BA5DDCC24E79B7EF3C7673C9EAE6EC4807C16" +
            "AE2D6B1ABA4D3CF7D0359E56B92581538D30DB03E450E9F1997864186C7465DD506EFA6A884D9987B66A3A3D07D2F00C" +
            "E4EE6E8F6269F9876203A2D82B3AA3C845E160F4F06C5D02C9AB67B2686F9E11128A273159535CE4C2990D863511F53D" +
            "D95953D363C007FD767B941C19178765",
            16,
        )
        val expected =
            "QAAAAJOtJrhlhxcZHJR7dv0HwGPTU1nZPfURNYYNmcLkXFNZMSeKEhGeb2iyZ6vJAl1s8PRg4UXIozor2KIDYof5aWKPbu7k" +
            "DPDSBz06araHmU2IavpuUN1ldGwYZHiZ8elQ5APbMI1TgSW5Vp410Pc8Tboaay2uFnyAxG6unjxnx/N+m+ckzN2la08czdHm" +
            "rdvrpwVfex8fZFZjhHIF3qMk6un+1ck6nX485IrbgIhsvZsmZW+9KByePlMfWs8KlwIL9jtMgtZ35Jr3bVe9Yulg7MB4B3rM" +
            "a6Po3WP1g3vZ+RnmACKtQQy3Wgr0KuGDSIYscJWs9qYhkRUbxUu/i9192A08RGSt/ybrnHmvjyX1TWMUh8JTatcgYXx3vO4j" +
            "oTBFtorlYdRxE0GfCe7NX4h1EbcsJSl6goDVZIK7h5WAi++ddt3GQgzsiXAe0I3XC3z1hHJSJBY9EEatRH61kBkW5aKJlnKe" +
            "7R/+k3su/SRuStm7THCam8E6kRWlLbTKV7Y35keTAm4Tztir44GqJX/neKLvb+wWbJobSWCjA5ueN8siildHpcv8vCcT18EB" +
            "u1B0ZImbU1sg8BPUYl5mwYe5AMYp8NRkfGzZS4Yc0qesM3C5BbhXvGzeHMAyefFx3AOIkefGclWJps9tkAmG19PkXVDgA9aU" +
            "2wbM8e9V9msQP4ovs5DtUwEAAQA=" +
            " AnyLeap@phone"

        assertEquals(expected, adbPublicKey(key(modulus)))
    }

    @Test
    fun `a key of another size is refused`() {
        val short = BigInteger.ONE.shiftLeft(1023).add(BigInteger.ONE)

        assertThrows(IllegalArgumentException::class.java) { adbPublicKey(key(short)) }
    }
}
