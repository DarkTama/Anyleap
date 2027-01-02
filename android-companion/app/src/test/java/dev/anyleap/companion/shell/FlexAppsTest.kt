package dev.anyleap.companion.shell

import dev.anyleap.companion.data.FLEX_PAUSED_JSON
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong
import kotlin.concurrent.thread
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

private const val SELF = 6300

private const val ONE = """
  * Task{c #20 type=standard}
    * Hist  #0: ActivityRecord{3 u0 app.one/.Main t20}
      app=ProcessRecord{abd 4200:app.one/u0a201}
"""
private const val TWO = """
  * Task{b #25 type=standard}
    * Hist  #0: ActivityRecord{2 u0 app.two/.Main t25}
      app=ProcessRecord{abc 4100:app.two/u0a200}
"""

private fun dump(vararg tasks: String) =
    "Display #0 (activities from top to bottom):\n" +
        "  * Task{a #1 type=standard}\n" +
        "    * Hist  #0: ActivityRecord{1 u0 phone.only/.Main t1}\n" +
        "Display #12 (activities from top to bottom):" + tasks.joinToString("") { it.trimEnd() } + "\n"

private const val PS = "USER UID PID NAME\n" +
    "u0_a200 10200 4100 app.two\n" +
    "u0_a201 10201 4200 app.one\n" +
    "u0_a300 10300 6100 dev.anyleap.companion\n" +
    "shell 2000 6200 anyleap_mirror\n" +
    "shell 2000 $SELF app_process\n"

private fun stat(pid: Int, jiffies: Int) = "$pid (x) S 1 1 0 0 -1 0 0 0 0 0 $jiffies 0 0 0"

class FlexAppsTest {
    private val phone = FakePhone()
    private val clock = AtomicLong()
    @Volatile private var live = true
    @Volatile private var activities = dump(TWO, ONE)
    @Volatile private var locked = false
    private val apps = FlexApps(phone, clock::get, SELF) { live }

    init {
        phone.answer = { line ->
            CommandResult(
                0,
                when {
                    line == "dumpsys activity activities" -> activities
                    line == "dumpsys power" -> "mWakefulness=Awake"
                    line == "dumpsys window policy" -> "mDreamingLockscreen=$locked"
                    line.startsWith("ps ") -> PS
                    line.startsWith("dumpsys meminfo") -> "TOTAL PSS: 1024"
                    else -> ""
                },
            )
        }
        phone.files["/proc/stat"] = "cpu  100 0 100 800"
        for (pid in listOf(4100, 4200, 6100, 6200, SELF)) phone.files["/proc/$pid/stat"] = stat(pid, 10)
    }

    @After
    fun close() = phone.listener.close()

    private fun ran(start: String) = synchronized(phone.ran) { phone.ran.count { it.startsWith(start) } }

    private val both = """{"tasks":[{"task":20,"package":"app.one","front":false},""" +
        """{"task":25,"package":"app.two","front":true}],"top":"app.two"}"""
    private val onlyTwo = """{"tasks":[{"task":25,"package":"app.two","front":true}],"top":"app.two"}"""

    @Test
    fun it_lists_and_switches_only_to_a_task_of_its_last_list() {
        assertEquals("""{"error":"gone"}""", apps.switch(12, 20))
        assertEquals(both, apps.tasks(12))
        assertEquals("""{"error":"gone"}""", apps.switch(12, 1))
        assertEquals("{}", apps.switch(12, 20))
        assertEquals(1, ran("am task focus 20"))
        assertEquals(1, ran("am "))
    }

    @Test
    fun a_task_that_moved_changed_or_ended_is_not_touched() {
        apps.tasks(12)
        activities = dump(TWO)
        assertEquals("""{"error":"gone"}""", apps.close(12, 20))
        activities = dump(TWO, ONE.replace("app.one", "app.other"))
        assertEquals("""{"error":"changed"}""", apps.close(12, 20))
        assertEquals("""{"error":"changed"}""", apps.switch(12, 20))
        activities = "Display #0 (activities from top to bottom):\n"
        assertEquals("""{"error":"failed"}""", apps.close(12, 20))
        assertEquals(0, ran("am "))
    }

    @Test
    fun a_close_is_done_only_when_the_list_says_so() {
        apps.tasks(12)
        assertEquals("""{"error":"refused"}""", apps.close(12, 20))
        val answer = phone.answer
        phone.answer = {
            if (it == "am stack remove 20") activities = dump(TWO)
            answer(it)
        }
        assertEquals(onlyTwo, apps.close(12, 20))
    }

    @Test
    fun all_apps_sends_the_menu_key_only_with_anyflex_in_front() {
        assertEquals("""{"opened":false}""", apps.allApps(12, false))
        val answer = phone.answer
        phone.answer = {
            // AnyFlex never comes to the front; the clock runs out.
            if (it == "dumpsys activity activities") clock.addAndGet(1_500)
            answer(it)
        }
        assertEquals("""{"error":"home"}""", apps.allApps(12, true))
        assertEquals(0, ran("input "))
        phone.answer = answer
        activities = dump(
            "\n  * Task{af #19 type=standard}\n" +
                "    * Hist  #0: ActivityRecord{1 u0 dev.anyleap.companion/.ui.flex.FlexActivity t19}",
        )
        assertEquals("""{"opened":true}""", apps.allApps(12, true))
        assertEquals(1, ran("input -d 12 keyevent 82"))
    }

    @Test
    fun the_first_reading_has_no_processor_figure_and_the_next_one_has() {
        assertEquals(
            """{"tasksKnown":true,"cpuTotal":null,"apps":[{"package":"app.one","cpu":null},""" +
                """{"package":"app.two","cpu":null}],"anyleapCpu":null}""",
            apps.load(12, false),
        )
        phone.files["/proc/stat"] = "cpu  200 0 200 1600"
        phone.files["/proc/4200/stat"] = stat(4200, 110)
        assertEquals(
            """{"tasksKnown":true,"cpuTotal":20.0,"apps":[{"package":"app.one","cpu":10.0},""" +
                """{"package":"app.two","cpu":0.0}],"anyleapCpu":0.0}""",
            apps.load(12, false),
        )
        // Its one process has ended: unknown, and only it.
        phone.files.remove("/proc/4200/stat")
        phone.files["/proc/stat"] = "cpu  300 0 300 2400"
        assertTrue("""{"package":"app.one","cpu":null},{"package":"app.two","cpu":0.0}""" in apps.load(12, false))
        assertEquals(0, ran("dumpsys meminfo"))
        assertTrue(phone.read.none { it == "/proc/meminfo" })
    }

    @Test
    fun a_locked_phone_is_not_read_and_gives_no_baseline() {
        apps.load(12, false)
        locked = true
        synchronized(phone.ran) { phone.ran.clear() }
        phone.read.clear()
        assertEquals(FLEX_PAUSED_JSON, apps.load(12, true))
        assertEquals(0, ran("ps "))
        assertEquals(0, ran("dumpsys activity"))
        assertTrue(phone.read.isEmpty())
        locked = false
        phone.files["/proc/stat"] = "cpu  200 0 200 1600"
        assertTrue(""""cpuTotal":null""" in apps.load(12, false))
    }

    @Test
    fun out_of_time_the_rest_of_the_memory_is_unknown() {
        val answer = phone.answer
        phone.answer = {
            val said = answer(it)
            if (it.startsWith("dumpsys meminfo")) clock.addAndGet(9_000)
            said
        }
        val said = apps.load(12, true)
        assertTrue(said, """"package":"app.one","cpu":null,"mem":1.0""" in said)
        assertTrue(said, """"package":"app.two","cpu":null,"mem":null""" in said)
        assertTrue(said, """"anyleapMem":null""" in said)
        assertEquals(1, ran("dumpsys meminfo"))
    }

    @Test
    fun a_command_that_hangs_lets_no_other_of_its_kind_pile_up() {
        val started = CountDownLatch(1)
        val release = CountDownLatch(1)
        val answer = phone.answer
        phone.answer = {
            if (it == "dumpsys activity activities") {
                started.countDown()
                release.await(3, TimeUnit.SECONDS)
            }
            answer(it)
        }
        var said = ""
        val listing = thread { said = apps.tasks(12) }
        assertTrue(started.await(3, TimeUnit.SECONDS))
        assertEquals("BUSY", apps.tasks(12))
        // Another kind is answered meanwhile.
        assertEquals("""{"error":"gone"}""", apps.switch(12, 20))
        release.countDown()
        listing.join(3_000)
        assertEquals(both, said)
    }

    @Test
    fun an_ended_flex_is_told_nothing_and_a_new_one_starts_empty() {
        apps.tasks(12)
        apps.load(12, false)
        phone.files["/proc/stat"] = "cpu  200 0 200 1600"
        live = false
        assertEquals("GONE", apps.tasks(12))
        val next = FlexApps(phone, clock::get, SELF) { true }
        assertEquals("""{"error":"gone"}""", next.close(12, 20))
        assertTrue(""""cpuTotal":null""" in next.load(12, false))
    }
}
