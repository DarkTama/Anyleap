package dev.anyleap.companion.data

import dev.anyleap.companion.platform.PHONE_SOUND_ASK_ID
import dev.anyleap.companion.platform.PHONE_SOUND_USE_ID
import dev.anyleap.companion.platform.SOUND_ASK_ID
import dev.anyleap.companion.platform.SOUND_USE_ID
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PhoneSoundTest {
    @Test
    fun a_mirror_wants_sound_only_when_asked_and_says_so_in_its_line() {
        val plain = MirrorWant(1600, 60, 8_000_000)
        assertEquals("MIRROR 1600 60 8000000 h264 main", plain.words())
        assertEquals(plain, MirrorWant.parse(plain.words()))
        val sound = MirrorWant(1600, 60, 8_000_000, sound = true)
        assertTrue(sound.words().endsWith(" main sound"))
        assertEquals(sound, MirrorWant.parse(sound.words()))
        // Anything else after `main` is refused.
        assertNull(MirrorWant.parse("MIRROR 1600 60 8000000 h264 main loud"))
        assertNull(MirrorWant.parse("MIRROR 1600 60 8000000 h264 main sound sound"))
    }

    @Test
    fun the_server_is_started_with_raw_audio_only_when_sound_is_asked() {
        val plain = serverCommand(MirrorWant(1600, 60, 8_000_000), "5.0.1", 7)
        assertTrue(plain.contains("audio=false"))
        assertFalse(plain.any { it.startsWith("audio_codec=") })
        val sound = serverCommand(MirrorWant(1600, 60, 8_000_000, sound = true), "5.0.1", 7)
        assertTrue(sound.contains("audio=true"))
        assertTrue(sound.contains("audio_codec=raw"))
        assertTrue(sound.contains("audio_source=output"))
        // The control connection still comes after the audio one, and nothing is a shell line.
        assertTrue(sound.contains("control=true"))
        assertFalse(sound.any { it.contains(" ") || it.contains(";") })
    }

    @Test
    fun the_audio_only_server_has_no_video_and_raw_sound() {
        val args = soundCommand("5.0.1", 7)
        assertTrue(args.contains("video=false"))
        assertTrue(args.contains("audio=true"))
        assertTrue(args.contains("audio_codec=raw"))
        assertTrue(args.contains("control=false"))
        assertTrue(args.contains("tunnel_forward=true"))
    }

    @Test
    fun sound_attaches_only_to_the_owning_pc_of_a_sound_mirror() {
        assertTrue(soundAttachAllowed("a", "a", sound = true, active = true))
        assertFalse("other PC", soundAttachAllowed("b", "a", sound = true, active = true))
        assertFalse("mirror without sound", soundAttachAllowed("a", "a", sound = false, active = true))
        assertFalse("no session", soundAttachAllowed("a", "a", sound = true, active = false))
        assertFalse("no owner", soundAttachAllowed(null, "a", sound = true, active = true))
    }

    @Test
    fun phone_sound_has_its_own_ask_and_use_notification_ids() {
        assertEquals(14, PHONE_SOUND_ASK_ID)
        assertEquals(11, PHONE_SOUND_USE_ID)
        // PC sound's use notice no longer replaces the Helper Mirror notice (id 9).
        assertEquals(15, SOUND_USE_ID)
        assertEquals(8, SOUND_ASK_ID)
        assertEquals(4, setOf(SOUND_ASK_ID, SOUND_USE_ID, PHONE_SOUND_USE_ID, PHONE_SOUND_ASK_ID).size)
    }

    @Test
    fun the_audio_only_right_is_stored_and_off_for_old_files() {
        val file = java.nio.file.Files.createTempFile("pcs-sound", ".json").toFile()
        try {
            file.writeText("[]")
            val store = PairedPcStore(file)
            store.upsert(PairedPc("aaaa", "Desk", listOf("h"), 4181, "f", null, 0))
            assertFalse(store.list().single().mayHearSound)
            store.upsert(store.list().single().copy(mayHearSound = true))
            assertEquals(true, PairedPcStore(file).list().single().mayHearSound)
            // A file from before the right: off.
            file.writeText(
                """[{"pcId":"aaaa","name":"Desk","hosts":["h"],"port":4181,"fingerprint":"f","pairedAtMs":0}]""",
            )
            assertFalse(PairedPcStore(file).list().single().mayHearSound)
            assertNotNull(PairedPcStore(file).list().single())
        } finally {
            file.delete()
        }
    }
}
