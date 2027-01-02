package dev.anyleap.companion.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.anyleap_proto.TransferAnswer

/** The dump texts are those of the Rust tests (`flex_adb.rs`, `flex_orientation.rs`). */
class FlexTasksTest {
    private fun listed(dump: String, display: Int) =
        taskbarTasks(parseDisplayTasks(dump, display)!!).map { Triple(it.task, it.packageName, it.front) }

    @Test
    fun the_package_comes_from_the_hist_line_not_the_affinity_or_a_resumed_line() {
        val dump = """
            |Display #0 (activities from top to bottom):
            |  * Task{aaa #10 type=standard A=10100:com.phone.only}
            |    * Hist  #0: ActivityRecord{1 u0 com.phone.only/.Main t10}
            |Display #7 (activities from top to bottom):
            |  ResumedActivity: ActivityRecord{999 u0 com.wrong.otherdisplay/.Main t999}
            |  * Task{bbb #25 type=standard A=10200:com.wrong.affinity}
            |    * Hist  #0: ActivityRecord{2 u0 com.real.browser/.Main t25}
            |      app=ProcessRecord{abc 4100:com.real.browser/u0a200}
            |  * Task{ccc #20 type=standard A=10201:com.other.affinity}
            |    * Hist  #0: ActivityRecord{3 u0 com.real.notes/.Editor t20}
            |  * Task{ddd #19 type=standard A=10202:dev.anyleap.companion}
            |    * Hist  #0: ActivityRecord{4 u0 dev.anyleap.companion/.ui.flex.FlexActivity t19}
            |""".trimMargin()
        val tasks = parseDisplayTasks(dump, 7)!!
        assertFalse(anyflexInFront(tasks))
        assertEquals("com.real.browser", tasks.first().processName)
        assertEquals(10_200, tasks.first().uid)
        assertEquals(
            listOf(Triple(20, "com.real.notes", false), Triple(25, "com.real.browser", true)),
            listed(dump, 7),
        )
    }

    @Test
    fun nested_child_tasks_and_home_tasks_are_excluded() {
        val dump = """
            |Display #12 (activities from top to bottom):
            |  * Task{root1 #50 type=standard A=10200:com.wrapper}
            |    * Task{child1 #51 type=standard A=10201:com.nested.app}
            |      * Hist  #0: ActivityRecord{1 u0 com.nested.app/.Main t51}
            |  * Task{home1 #40 type=home A=10001:com.launcher.home}
            |    * Hist  #0: ActivityRecord{2 u0 com.launcher.home/.Home t40}
            |  * Task{direct1 #45 type=standard A=10202:com.direct.app}
            |    * Hist  #0: ActivityRecord{3 u0 com.direct.app/.Main t45}
            |""".trimMargin()
        assertEquals(listOf(Triple(45, "com.direct.app", false)), listed(dump, 12))
    }

    @Test
    fun a_name_that_is_no_package_is_not_listed_and_promotes_nothing() {
        val dump = """
            |Display #3 (activities from top to bottom):
            |  * Task{a #9 type=standard}
            |    * Hist  #0: ActivityRecord{1 u0 com.bad;rm.x/.Main t9}
            |  * Task{b #8 type=standard}
            |    * Hist  #0: ActivityRecord{2 u0 com.example.ok/.Main t8}
            |""".trimMargin()
        assertEquals(listOf(Triple(8, "com.example.ok", false)), listed(dump, 3))
    }

    @Test
    fun anyflex_in_front_leaves_no_app_marked_front_and_displays_stay_apart() {
        val dump = """
            |Display #9 (activities from top to bottom):
            |  * Task{af #19 type=standard}
            |    * Hist  #0: ActivityRecord{1 u0 dev.anyleap.companion/.ui.flex.FlexActivity t19}
            |  * Task{app #21 type=standard}
            |    * Hist  #0: ActivityRecord{2 u0 com.example.mail/.Main t21}
            |Display #8 (activities from top to bottom):
            |  * Task{b #21 type=standard}
            |    * Hist  #0: ActivityRecord{2 u0 com.app.two/.Main t21}
            |""".trimMargin()
        assertTrue(anyflexInFront(parseDisplayTasks(dump, 9)!!))
        assertEquals(listOf(Triple(21, "com.example.mail", false)), listed(dump, 9))
        assertEquals(listOf(Triple(21, "com.app.two", true)), listed(dump, 8))
        assertNull(parseDisplayTasks(dump, 99))
    }

    @Test
    fun the_top_app_is_read_only_of_the_asked_display() {
        val dump = """
            |Display #0 (activities from top to bottom):
            |    topResumedActivity=ActivityRecord{1 u0 phone.app/.Main t1}
            |Display #7 (activities from top to bottom):
            |  * Task{abc #9 type=standard}
            |      * Hist  #0: ActivityRecord{2 u10 app.one/.Main t9}
            |Display #8 (activities from top to bottom):
            |    topResumedActivity=ActivityRecord{3 u0 app.two/app.two.Main t12}
            |      * Hist  #0: ActivityRecord{4 u0 app.below/.Main t12}
            |Display #9 (activities from top to bottom):
            |""".trimMargin()
        assertEquals("app.one", parseTopApp(dump, 7))
        assertEquals("app.two", parseTopApp(dump, 8))
        assertEquals("", parseTopApp(dump, 9))
        assertNull(parseTopApp(dump, 3))
        assertNull(parseTopApp("", 7))
    }

    @Test
    fun android_uid_tags_parse_as_on_the_pc() {
        val read = mapOf(
            "u0a332" to 10_332, "u0_a332" to 10_332, "u10a15" to 1_010_015, "u0_i1" to 99_001,
            "u0i999" to 99_999, "u10_i5" to 1_099_005, "u0_i9001" to null, "u0a90000" to null,
            "u0_i4294967295" to null, "1000" to 1_000, "invalid" to null,
        )
        for ((tag, uid) in read) assertEquals(tag, uid, androidUid(tag))
    }

    /** The Rust test `the_answers_of_the_phone_are_read` reads the same text. */
    @Test
    fun no_more_tasks_are_listed_than_the_pc_takes() {
        val many = (1..MAX_LISTED_TASKS + 6).map { ParsedTask(it, "app.n$it", false) }
        assertEquals((1..MAX_LISTED_TASKS).toList(), taskbarTasks(many).map { it.task })
    }

    @Test
    fun the_list_is_written_as_the_pc_reads_it() {
        val tasks = listOf(ParsedTask(20, "com.real.notes", false), ParsedTask(25, "com.real.browser", true))
        assertEquals(
            """{"tasks":[{"task":20,"package":"com.real.notes","front":false},""" +
                """{"task":25,"package":"com.real.browser","front":true}],"top":"com.real.browser"}""",
            flexTasksJson(tasks, "com.real.browser"),
        )
        assertEquals("""{"tasks":[]}""", flexTasksJson(emptyList(), null))
        assertEquals("""{"error":"gone"}""", flexErrorJson("gone"))
    }

    @Test
    fun the_taskbars_commands_are_read_back_and_nothing_else_is() {
        for (command in listOf(
            FlexCommand.Tasks(7u), FlexCommand.Switch(7u, 12), FlexCommand.Close(7u, 12),
            FlexCommand.AllApps(7u), FlexCommand.Load(7u, true), FlexCommand.Load(7u, false),
        )) {
            assertEquals(command, FlexCommand.parse(command.words()))
        }
        for (line in listOf(
            "FLEXDO 7 SWITCH", "FLEXDO 7 SWITCH -1", "FLEXDO 7 CLOSE 1;id", "FLEXDO 7 CLOSE 99999999999",
            "FLEXDO 7 LOAD 2", "FLEXDO 7 LIST 1", "FLEXDO 0 LIST",
        )) {
            assertNull(line, FlexCommand.parse(line))
        }
        assertEquals(TransferAnswer.Busy, flexDoAnswer("BUSY"))
    }
}
