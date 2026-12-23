package dev.anyleap.companion.ui.money

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.anyleap_proto.LargeIncomeLimit
import uniffi.anyleap_proto.MoneySourceConfig
import uniffi.anyleap_proto.MoneySourceType
import uniffi.anyleap_proto.TransactionRetention

class MoneySourcesModelTest {
    // Unit tests run with android-companion/app as the working directory.
    private val storage = File("../../src/lib/notificationStorage.ts").readText()
    private val general = File("../../src/components/settings/GeneralSection.tsx").readText()

    /** `key: "value",` lines inside the object that starts at [header]. */
    private fun block(header: String): String = storage.substringAfter(header).substringBefore("};")

    @Test
    fun the_types_and_their_labels_equal_the_desktops() {
        val labels = Regex("(\\w+):\\s*\"([^\"]+)\"").findAll(block("export const MONEY_SOURCE_TYPE_LABELS"))
            .associate { it.groupValues[1] to it.groupValues[2] }
        assertEquals(labels, SOURCE_KINDS.associate { it.web to it.label })
        // Same order as the desktop's picker.
        assertEquals(
            Regex("const MONEY_SOURCE_TYPES: MoneySourceType\\[\\] = \\[([^\\]]+)\\]").find(general)!!.groupValues[1]
                .split(",").map { it.trim().trim('"') },
            SOURCE_KINDS.map { it.web },
        )
    }

    @Test
    fun the_templates_equal_the_desktops() {
        val templates = Regex("(\\w+):\\s*\\[\\{ id: \"(\\w+)\", label: \"([^\"]+)\" \\}\\]")
            .findAll(block("export const RULE_TEMPLATES_BY_TYPE"))
            .associate { it.groupValues[1] to (it.groupValues[2] to it.groupValues[3]) }
        assertEquals(4, templates.size)
        assertEquals(templates, SOURCE_KINDS.associate { it.web to (it.template to it.templateLabel) })
    }

    @Test
    fun the_wire_names_are_the_ones_the_core_stores() {
        assertEquals(
            listOf(MoneySourceType.BANK, MoneySourceType.EWALLET, MoneySourceType.PAYLATER, MoneySourceType.CREDIT_CARD),
            SOURCE_KINDS.map { it.type },
        )
    }

    @Test
    fun the_way_ids_and_labels_are_made_equals_the_desktops() {
        assertTrue(storage.contains("return `src_\${type}_\${idx}`;"))
        assertTrue(storage.contains("let idx = 1;"))
        assertTrue(general.contains("label: `\${appLabel} \${MONEY_SOURCE_TYPE_LABELS[type]}`"))
        assertTrue(storage.contains("transferMatchWindowMinutes: 15"))
        assertTrue(storage.contains("Math.max(1, Math.min(60, Math.round(value)))"))
        assertTrue(storage.contains("export type TransactionRetention = \"1y\" | \"2y\" | \"forever\";"))
        assertEquals(15, DEFAULT_WINDOW_MINUTES)
        assertEquals(1..60, WINDOW_RANGE)
    }

    private fun src(id: String, type: MoneySourceType = MoneySourceType.BANK) =
        MoneySourceConfig(id, type, "generic_bank", true, null)

    @Test
    fun a_new_id_is_the_first_free_number_of_its_type() {
        assertEquals("src_bank_1", newSourceId(emptyList(), MoneySourceType.BANK))
        assertEquals("src_bank_2", newSourceId(listOf(src("src_bank_1")), MoneySourceType.BANK))
        assertEquals("src_bank_1", newSourceId(listOf(src("src_bank_2")), MoneySourceType.BANK))
        assertEquals("src_credit_card_1", newSourceId(listOf(src("src_bank_1")), MoneySourceType.CREDIT_CARD))
    }

    @Test
    fun adding_several_types_gives_each_its_template_and_a_default_name() {
        val out = addSources(emptyList(), "Sample Wallet", listOf(MoneySourceType.EWALLET, MoneySourceType.PAYLATER), null)
        assertEquals(listOf("src_ewallet_1", "src_paylater_1"), out.map { it.id })
        assertEquals(listOf("generic_ewallet", "generic_paylater"), out.map { it.rule_template() })
        assertEquals(listOf("Sample Wallet E-wallet", "Sample Wallet Paylater"), out.map { it.label })
        assertTrue(out.all { it.enabled })
    }

    @Test
    fun an_own_name_is_used_as_it_is_for_one_type_and_as_a_prefix_for_several() {
        assertEquals("Daily", addSources(emptyList(), "App", listOf(MoneySourceType.BANK), "  Daily ").single().label)
        assertEquals(
            listOf("Daily Bank", "Daily Credit card"),
            addSources(emptyList(), "App", listOf(MoneySourceType.BANK, MoneySourceType.CREDIT_CARD), "Daily").map { it.label },
        )
        assertEquals("App Bank", addSources(emptyList(), "App", listOf(MoneySourceType.BANK), "   ").single().label)
    }

    @Test
    fun adding_keeps_the_sources_the_app_already_had() {
        val had = listOf(src("src_bank_1"))
        val out = addSources(had, "App", listOf(MoneySourceType.BANK), null)
        assertEquals(listOf("src_bank_1", "src_bank_2"), out.map { it.id })
    }

    @Test
    fun renaming_a_source_clears_the_name_when_empty() {
        val s = listOf(src("src_bank_1"), src("src_bank_2"))
        assertEquals("Mine", renameSource(s, "src_bank_2", " Mine ")[1].label)
        assertNull(renameSource(s, "src_bank_2", "  ")[1].label)
        assertNull(renameSource(s, "src_bank_2", "Mine")[0].label)
    }

    @Test
    fun a_source_is_switched_off_and_removed_by_its_id() {
        val s = listOf(src("src_bank_1"), src("src_bank_2"))
        assertEquals(listOf(true, false), switchSource(s, "src_bank_2", false).map { it.enabled })
        assertEquals(listOf("src_bank_2"), removeSource(s, "src_bank_1").map { it.id })
        assertTrue(removeSource(listOf(src("src_bank_1")), "src_bank_1").isEmpty())
    }

    @Test
    fun removing_a_source_says_that_its_history_stays() {
        assertTrue(REMOVE_SOURCE_NOTE.contains("stay"))
        assertTrue(REMOVE_SOURCE_NOTE.contains("Nothing new"))
    }

    @Test
    fun a_shorter_time_asks_first_and_a_longer_one_does_not() {
        assertTrue(shortens(TransactionRetention.TWO_YEARS, TransactionRetention.ONE_YEAR))
        assertTrue(shortens(TransactionRetention.FOREVER, TransactionRetention.TWO_YEARS))
        assertTrue(shortens(TransactionRetention.FOREVER, TransactionRetention.ONE_YEAR))
        assertFalse(shortens(TransactionRetention.ONE_YEAR, TransactionRetention.FOREVER))
        assertFalse(shortens(TransactionRetention.ONE_YEAR, TransactionRetention.ONE_YEAR))
        assertEquals(listOf("1 year", "2 years", "Forever"), RETENTIONS.map { it.second })
    }

    @Test
    fun the_confirmation_tells_the_truth_about_when_old_ones_go() {
        val text = shortenText(TransactionRetention.ONE_YEAR)
        assertTrue(text.contains("older than 1 year"))
        assertTrue(text.contains("deleted"))
        assertTrue(text.contains("next transaction"))
        assertTrue(text.contains("cannot be undone"))
    }

    @Test
    fun the_matching_window_is_one_to_sixty_minutes() {
        assertEquals(15, parseWindow("15"))
        assertEquals(1, parseWindow(" 1 "))
        assertEquals(60, parseWindow("60"))
        assertNull(parseWindow("0"))
        assertNull(parseWindow("61"))
        assertNull(parseWindow(""))
        assertNull(parseWindow("abc"))
        assertNull(parseWindow("-5"))
    }

    @Test
    fun a_large_income_limit_is_typed_in_the_amounts_you_see_and_stored_in_minor_units() {
        assertEquals(500_000_000L, limitFromText("5000000"))
        assertEquals(500_000_000L, limitFromText("5,000,000"))
        assertEquals(1_250L, limitFromText("12.50"))
        assertNull(limitFromText(""))
        assertNull(limitFromText("0"))
        assertNull(limitFromText("-3"))
        assertNull(limitFromText("x"))
        assertEquals("5,000,000", limitText(500_000_000L))
        assertEquals("12.5", limitText(1_250L))
    }

    @Test
    fun a_limit_is_set_per_currency_and_cleared_with_null() {
        val had = listOf(LargeIncomeLimit("IDR", 100L))
        assertEquals(listOf(LargeIncomeLimit("IDR", 100L), LargeIncomeLimit("USD", 5_000L)), withLimit(had, "USD", 5_000L))
        assertEquals(listOf(LargeIncomeLimit("IDR", 7L)), withLimit(had, "IDR", 7L))
        assertTrue(withLimit(had, "IDR", null).isEmpty())
    }

    @Test
    fun currencies_with_a_limit_but_no_transactions_are_still_listed() {
        assertEquals(listOf("IDR", "USD"), limitCurrencies(listOf("IDR"), listOf(LargeIncomeLimit("USD", 1L))))
    }

    @Test
    fun a_source_for_the_filter_is_the_package_and_the_id() {
        assertEquals("com.example.wallet::src_ewallet_1", sourceKey("com.example.wallet", "src_ewallet_1"))
    }

    private fun MoneySourceConfig.rule_template() = ruleTemplate

    @Test
    fun the_limit_says_what_will_be_marked_so_a_dot_is_not_a_surprise() {
        assertEquals("Marks income of IDR 5,000 or more.", limitHint("5,000", "IDR"))
        assertEquals("Marks income of IDR 5,000 or more.", limitHint("5000", "IDR"))
        // A dot is a decimal point here: this is five, and the text shows it.
        assertEquals("Marks income of IDR 5 or more.", limitHint("5.000", "IDR"))
        assertEquals("Marks income of USD 12.50 or more.", limitHint("12.5", "usd"))
        assertEquals(null, limitHint("abc", "IDR"))
        assertEquals(null, limitHint("", "IDR"))
    }
}
