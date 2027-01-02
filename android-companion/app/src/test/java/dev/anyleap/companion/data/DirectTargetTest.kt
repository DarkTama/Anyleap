package dev.anyleap.companion.data

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.anyleap_proto.DirectPeer
import uniffi.anyleap_proto.DirectTarget
import uniffi.anyleap_proto.InputAction
import uniffi.anyleap_proto.InputPanel
import uniffi.anyleap_proto.InputPoint
import uniffi.anyleap_proto.ScreenInput

class DirectTargetTest {
    private val fp = "ab".repeat(32)
    private val token = "cd".repeat(32)

    private fun endpoint(host: String = "192.168.1.20", port: String = "45678", fp: String = this.fp, token: String = this.token) =
        parseDirectEndpoint(host, port, fp, token)

    private fun accepted(host: String) {
        assertNotNull(host, endpoint(host = host))
    }

    private fun rejected(host: String) {
        assertNull(host, endpoint(host = host))
    }

    @Test
    fun privateAndLinkLocalLiteralsAreAccepted() {
        listOf(
            "10.0.0.1",
            "10.255.255.254",
            "172.16.0.1",
            "172.31.255.254",
            "192.168.0.1",
            "192.168.255.254",
            "169.254.1.2",
            "fc00::1",
            "fd12:3456:789a::1",
            "fe80::1",
        ).forEach(::accepted)
    }

    @Test
    fun publicLoopbackMulticastAndInvalidLiteralsAreRejected() {
        listOf(
            "8.8.8.8",
            "1.1.1.1",
            "172.15.0.1",
            "172.32.0.1",
            "192.169.0.1",
            "127.0.0.1",
            "0.0.0.0",
            "224.0.0.1",
            "169.253.0.1",
            "2001:db8::1",
            "::1",
            "::",
            "ff02::1",
            "fe00::1",
            "localhost",
            "pc.local",
            "example.com",
            "",
            "192.168.1",
            "192.168.1.256",
            "192.168.1.01",
            "192.168.1.1 ",
            "fe80::1%wlan0",
            "[fe80::1]",
        ).forEach(::rejected)
    }

    @Test
    fun portAndHexFieldsAreStrictlyChecked() {
        assertNull(endpoint(port = "0"))
        assertNull(endpoint(port = "65536"))
        assertNull(endpoint(port = "-1"))
        assertNull(endpoint(port = "abc"))
        assertNull(endpoint(port = "123456"))
        assertNotNull(endpoint(port = "1"))
        assertNotNull(endpoint(port = "65535"))

        assertNull(endpoint(fp = "ab".repeat(31)))
        assertNull(endpoint(fp = "ab".repeat(32) + "a"))
        assertNull(endpoint(fp = "AB".repeat(32)))
        assertNull(endpoint(fp = "zz".repeat(32)))
        assertNull(endpoint(token = "cd".repeat(31)))
        assertNull(endpoint(token = "cd".repeat(32) + "0"))
        assertNull(endpoint(token = "CD".repeat(32)))
        assertNull(endpoint(token = "nothex".repeat(10) + "abcd"))
    }

    @Test
    fun commandLinesRoundTripAndRejectWrongShapes() {
        val ep = endpoint()!!
        val line = ep.line(DIRECT_SOUND_WORD)
        assertEquals("$DIRECT_SOUND_WORD 192.168.1.20 45678 $fp $token", line)
        val parsed = parseDirectCommand(line, DIRECT_SOUND_WORD)
        assertEquals(ep, parsed?.endpoint)
        assertEquals("", parsed?.rest)

        val mirror = ep.line(DIRECT_MIRROR_WORD, "MIRROR 1600 60 8000000 h264 main sound control")
        assertTrue(mirror.length > MAX_LINE)
        assertTrue(mirror.length <= MAX_COMMAND_LINE)
        val parsedMirror = parseDirectCommand(mirror, DIRECT_MIRROR_WORD)
        assertEquals(ep, parsedMirror?.endpoint)
        assertEquals("MIRROR 1600 60 8000000 h264 main sound control", parsedMirror?.rest)

        assertNull(parseDirectCommand(line, DIRECT_MIRROR_WORD))
        assertNull(parseDirectCommand(mirror, DIRECT_SOUND_WORD))
        assertNull(parseDirectCommand("$DIRECT_SOUND_WORD 192.168.1.20 45678 $fp $token extra", DIRECT_SOUND_WORD))
        assertNull(parseDirectCommand("$DIRECT_SOUND_WORD 8.8.8.8 45678 $fp $token", DIRECT_SOUND_WORD))
        assertNull(parseDirectCommand("$DIRECT_SOUND_WORD 192.168.1.20 45678 $fp", DIRECT_SOUND_WORD))
    }

    @Test
    fun thePcTargetAndPeerMakeAValidatedEndpoint() {
        val target = DirectTarget(45678u.toUShort(), token)
        val peer = DirectPeer("192.168.1.20", fp)
        assertEquals(endpoint(), directEndpoint(target, peer))
        assertNull(directEndpoint(null, peer))
        assertNull(directEndpoint(target, null))
        assertNull(directEndpoint(DirectTarget(0u, token), peer))
        assertNull(directEndpoint(target, DirectPeer("8.8.8.8", fp)))
        assertNull(directEndpoint(target, DirectPeer("192.168.1.20", "ab".repeat(31))))
    }

    @Test
    fun magicAndMimeTypesMatchTheWireContract() {
        assertEquals(0x44495243, DIRECT_MEDIA_MAGIC)
        assertArrayEquals(byteArrayOf(0x44, 0x49, 0x52, 0x43), DIRECT_MEDIA_MAGIC_BYTES)
        assertEquals("DIRC", String(DIRECT_MEDIA_MAGIC_BYTES, Charsets.US_ASCII))
        assertEquals("video/h264;direct", DIRECT_VIDEO_MIME)
        assertEquals("video/h264;control;direct", DIRECT_CONTROL_MIME)
    }

    private val at = InputPoint(1u, 2u, 720u, 1600u)

    @Test
    fun everyScreenInputShapeOfThePcIsParsed() {
        val shapes = mapOf(
            """{"kind":"touch","finger":0,"action":"down","at":{"x":1,"y":2,"w":720,"h":1600},"pressure":1000}"""
                to ScreenInput.Touch(0u, InputAction.DOWN, at, 1000u),
            """{"kind":"mouse","action":"hover","button":0,"buttons":0,"at":{"x":1,"y":2,"w":720,"h":1600}}"""
                to ScreenInput.Mouse(InputAction.HOVER, 0u, 0u, at),
            """{"kind":"wheel","at":{"x":1,"y":2,"w":720,"h":1600},"dx":0.5,"dy":-1,"buttons":0}"""
                to ScreenInput.Wheel(at, 0.5f, -1f, 0u),
            """{"kind":"back","down":true}""" to ScreenInput.Back(true),
            """{"kind":"key","down":true,"code":29,"repeat":0,"meta":65}"""
                to ScreenInput.Key(true, 29u, 0u, 65u),
            """{"kind":"text","text":"a"}""" to ScreenInput.Text("a"),
            """{"kind":"panel","what":"notifications"}""" to ScreenInput.Panel(InputPanel.NOTIFICATIONS),
            """{"kind":"panel","what":"rotate"}""" to ScreenInput.Panel(InputPanel.ROTATE),
            """{"kind":"screen","on":false}""" to ScreenInput.Screen(false),
            """{"kind":"resize","width":800,"height":600}""" to ScreenInput.Resize(800u, 600u),
            """{"kind":"lift"}""" to ScreenInput.Lift,
            """{"kind":"held"}""" to ScreenInput.Held,
        )
        for ((json, want) in shapes) {
            assertEquals(json, want, parseDirectInput(json))
        }
    }

    @Test
    fun malformedOrUnknownDirectInputBecomesOther() {
        listOf(
            """{"kind":"shell","line":"reboot"}""",
            """{"kind":"key","down":true,"code":-1,"repeat":0,"meta":0}""",
            """{"kind":"key","down":true,"code":29}""",
            """{"kind":"touch","finger":0,"action":"down","pressure":1}""",
            """{"kind":"panel","what":"other"}""",
            """{"kind":"screen","on":"yes"}""",
            """{"kind":"text","text":5}""",
            """not json""",
            "",
            """[]""",
        ).forEach { json ->
            assertEquals(json, ScreenInput.Other, parseDirectInput(json))
        }
    }
}
