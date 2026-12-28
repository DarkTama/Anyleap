package dev.anyleap.companion.data

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import uniffi.anyleap_proto.FlexWire

class FlexSupportTest {
    @get:Rule
    val folder = TemporaryFolder()

    @Test
    fun the_feature_decides_and_the_note_holds_for_one_system_version() {
        assertEquals(FlexWire.SUPPORTED, flexSupport(true, null, "build-1"))
        assertEquals(FlexWire.WORKS, flexSupport(true, "build-1", "build-1"))
        assertEquals(FlexWire.SUPPORTED, flexSupport(true, "build-1", "build-2"))
        assertEquals(FlexWire.UNSUPPORTED, flexSupport(false, "build-1", "build-1"))
        assertEquals(FlexWire.UNSUPPORTED, flexSupport(false, null, "build-1"))
    }

    @Test
    fun the_note_is_kept_and_written_once_per_system_version() {
        val file = File(folder.root, "flex-worked")
        val note = FlexNote(file)
        assertNull(note.worked.value)
        note.note("build-1")
        assertEquals("build-1", note.worked.value)
        assertEquals("build-1", FlexNote(file).worked.value)

        file.delete()
        note.note("build-1")
        assertEquals(false, file.exists())
        note.note("build-2")
        assertEquals("build-2", FlexNote(file).worked.value)
    }

    @Test
    fun the_settings_row_says_what_is_known() {
        assertEquals("Flex works on this phone", flexLine(FlexWire.WORKS))
        assertEquals("Flex should work on this phone", flexLine(FlexWire.SUPPORTED))
        assertEquals(
            "This phone does not allow apps on a second screen, which Flex needs",
            flexLine(FlexWire.UNSUPPORTED),
        )
    }
}
