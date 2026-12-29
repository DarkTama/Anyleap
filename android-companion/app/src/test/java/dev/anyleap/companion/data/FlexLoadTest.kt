package dev.anyleap.companion.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The texts are those of the Rust tests in `flex_load.rs`. */
class FlexLoadTest {
    @Test
    fun isolated_processes_and_shared_system_uids_are_attributed_correctly() {
        val procs = parsePs(
            """
            |USER       UID   PID NAME
            |u0_a332  10332  4100 com.example.browser
            |u0_a332  10332  4120 com.example.browser:privileged_process0
            |u0_i9001 99001  4150 com.example.browser:sandboxed_process0:web
            |u0_i9002 99002  4160 com.example.browser2:sandboxed_process0
            |u10_i9003 1099003 4170 com.example.browser:sandboxed_process0
            |system    1000  1200 system_server
            |system    1000  5200 com.android.settings
            |system    1000  5300 com.vendor.other
            |u0_a400  10400  6100 dev.anyleap.companion
            |shell     2000  6200 anyleap_mirror
            |""".trimMargin(),
        )
        assertEquals(10, procs.size)
        assertEquals(listOf(4100, 4120, 4150), appPids("com.example.browser", 10_332, null, procs))
        assertEquals(listOf(5200), appPids("com.android.settings", 1000, "com.android.settings", procs))
        // The Companion, the mirror server and the helper itself; nothing counted for an app.
        val claimed = setOf(4100, 4120, 4150, 5200)
        assertEquals(listOf(6100, 6200, 6300), anyleapPids(procs, 6300, claimed))
        assertEquals(listOf(6100, 6200), anyleapPids(procs, 0, claimed))
    }

    @Test
    fun two_apps_of_one_uid_keep_the_totals_known() {
        val procs = parsePs("u0_a200 10200 7 app.one\nu0_a200 10200 8 app.two\n")
        val tasks = listOf(ParsedTask(1, "app.one", false, uid = 10_200), ParsedTask(2, "app.two", false, uid = 10_200))
        val (groups, claimed) = attributeGroups(tasks, procs)
        assertEquals(listOf("app.one" to listOf(7, 8), "app.two" to emptyList()), groups)
        assertEquals(2, claimed.size)
        assertEquals(0.0, groupCpu(groups[1].second, true, 9.0, mapOf(7 to 1.0, 8 to 2.0))!!, 0.0)
    }

    @Test
    fun numbers_from_the_phone_are_finite_plausible_and_limited() {
        assertEquals(15, currentMa("15000\n"))
        for (text in listOf("750\n", "0\n", "999999999999\n", "bad")) assertNull(text, currentMa(text))
        assertEquals(750, currentMa("-750000\n"))
        for (bad in listOf("NaN", "Infinity", "-4", "1e30")) {
            assertNull(bad, pssMb("TOTAL PSS: $bad"))
            assertNull(bad, battery("temperature: ${bad}0000").temperature)
        }
        assertNull(meminfo("MemTotal: Infinity kB").first)
        assertTrue(parsePs("u0_a1 10001 5 app\n".repeat(8193)).isEmpty())
    }

    @Test
    fun memory_battery_and_heat_parse_honestly() {
        val (total, free) = meminfo(
            "MemTotal:       7639040 kB\nMemFree:         200000 kB\nMemAvailable:   1024000 kB\n",
        )
        assertEquals(7460.0, total!!, 0.01)
        assertEquals(1000.0, free!!, 0.01)
        assertEquals(265.0, pssMb("        TOTAL PSS:   271360            TOTAL RSS:   300000")!!, 0.0)
        val cell = battery("  status: 3\n  level: 69\n  temperature: 360\n")
        assertEquals(69, cell.level)
        assertEquals("discharging", cell.status)
        assertEquals(36.0, cell.temperature!!, 0.0)
        assertEquals("charging", battery("status: 2").status)
        assertEquals("full", battery("status: 5").status)
        assertEquals("normal", thermalStatus("Thermal Status: 0\n"))
        assertEquals("severe", thermalStatus("Thermal Status: 3\n"))
        assertNull(thermalStatus(""))
        assertEquals(150L, statJiffies("4100 (My (Weird) App) S 1 1 1 0 -1 4194304 100 0 0 0 120 30 0 0"))
    }

    @Test
    fun cpu_requires_two_readings() {
        val sampler = CpuSampler()
        val first = totalAndIdle("cpu  100 0 100 800 0 0 0 0 0 0\n")
        val second = totalAndIdle("cpu  200 0 200 1600 0 0 0 0 0 0\n")
        assertEquals(1000L to 800L, first)
        assertNull(sampler.sample(first, setOf(10), mapOf(10 to 50L)).first)
        val (total, perPid) = sampler.sample(second, setOf(10), mapOf(10 to 150L))
        assertEquals(20.0, total!!, 0.0)
        assertEquals(10.0, perPid[10]!!, 0.0)
        sampler.forget()
        assertNull(sampler.sample(second, setOf(10), mapOf(10 to 150L)).first)
    }

    private val psFirst = "USER UID PID NAME\n" +
        "u0_a332 10332 4100 com.example.browser\n" +
        "u0_a332 10332 4120 com.example.browser:tab0\n"
    private val psSecond = psFirst + "u0_a332 10332 4300 com.example.browser:tab1\n"
    private val statsFirst = "4100 (a) S 1 1 0 0 -1 0 0 0 0 0 60 40 0 0\n" +
        "4120 (b) S 1 1 0 0 -1 0 0 0 0 0 30 20 0 0\n"
    private val statsSecond = "4100 (a) S 1 1 0 0 -1 0 0 0 0 0 90 60 0 0\n" +
        "4300 (c) S 1 1 0 0 -1 0 0 0 0 0 20 10 0 0\n"

    private fun pids(ps: String) = parsePs(ps).map { it.pid }.toSet()

    private fun stats(text: String) =
        text.lines().filter { it.isNotEmpty() }.associate { it.substringBefore(' ').toInt() to statJiffies(it)!! }

    @Test
    fun a_new_process_counts_from_zero_and_an_ended_one_is_only_left_out() {
        val sampler = CpuSampler()
        sampler.sample(1000L to 800L, pids(psFirst), stats(statsFirst))
        val (total, perPid) = sampler.sample(2000L to 1600L, pids(psSecond), stats(statsSecond))
        assertEquals(8.0, groupCpu(listOf(4100, 4120, 4300), true, total, perPid)!!, 0.0001)
        assertNull(groupCpu(listOf(4120), true, total, perPid))
    }

    @Test
    fun a_process_that_ran_but_was_not_read_leaves_its_app_unknown() {
        val sampler = CpuSampler()
        sampler.sample(1000L to 800L, pids(psFirst), stats(statsFirst.lines().first()))
        val (total, perPid) = sampler.sample(2000L to 1600L, pids(psFirst), stats(statsFirst))
        assertNull(groupCpu(listOf(4100, 4120), true, total, perPid))
        // With no list of the last reading, nothing is taken for new.
        val other = CpuSampler()
        other.sample(1000L to 800L, emptySet(), emptyMap())
        val (all, each) = other.sample(2000L to 1600L, pids(psFirst), stats(statsFirst))
        assertNull(groupCpu(listOf(4100), true, all, each))
    }

    /** The Rust test `the_answers_of_the_phone_are_read` reads the same text. */
    @Test
    fun the_load_is_written_as_the_pc_reads_it() {
        val apps = listOf(AppShare("app.a", 8.0, 500.5), AppShare("app.b", null, null))
        val slow = SlowFigures(7460.0, 800.0, 265.0, 69, "discharging", 750, 36.0, "normal")
        assertEquals(
            """{"tasksKnown":true,"cpuTotal":20.0,"apps":[{"package":"app.a","cpu":8.0,"mem":500.5},""" +
                """{"package":"app.b","cpu":null,"mem":null}],"anyleapCpu":3.0,"slow":{"memTotal":7460.0,""" +
                """"memFree":800.0,"anyleapMem":265.0,"batteryLevel":69,"batteryStatus":"discharging",""" +
                """"batteryMa":750,"temp":36.0,"thermal":"normal"}}""",
            flexLoadJson(true, 20.0, apps, 3.0, slow),
        )
        assertEquals(
            """{"tasksKnown":false,"cpuTotal":null,"apps":[{"package":"app.a","cpu":null}],"anyleapCpu":null}""",
            flexLoadJson(false, null, listOf(AppShare("app.a", null)), null, null),
        )
    }
}
