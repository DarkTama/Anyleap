package dev.anyleap.companion.ui.money

import dev.anyleap.companion.data.MoneyState
import java.io.File
import java.time.Instant
import java.time.ZoneId
import java.util.Locale
import kotlinx.coroutines.runBlocking
import dev.anyleap.companion.platform.HandResult
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.anyleap_proto.DayTotals
import uniffi.anyleap_proto.ManualTx
import uniffi.anyleap_proto.MoneyDirectionFilter
import uniffi.anyleap_proto.MoneyOp
import uniffi.anyleap_proto.MoneyPeriod
import uniffi.anyleap_proto.MoneyRow
import uniffi.anyleap_proto.MoneyRowKind
import uniffi.anyleap_proto.MoneySourceType
import uniffi.anyleap_proto.TransactionRetention
import uniffi.anyleap_proto.TxClassification
import uniffi.anyleap_proto.TxDirection

/** Made-up apps and amounts only. */
class MoneyModelsTest {
    private fun row(
        id: String = "tx1",
        kind: MoneyRowKind = MoneyRowKind.TRANSACTION,
        cls: TxClassification = TxClassification.NORMAL,
        manual: TxClassification? = null,
        signed: Long = -4_500_000,
        category: String = "Food",
        nickname: String? = null,
        number: UInt? = null,
        label: String? = null,
        review: Boolean = false,
        at: Long = DAY,
        byHand: Boolean = false,
        note: String? = null,
    ) = MoneyRow(
        id, kind, at, "com.example.wallet", if (byHand) "Added by hand" else "Sample Wallet", label, MoneySourceType.EWALLET, nickname, number,
        if (number != null || nickname != null) "sa_1" else null, signed, 2u, "IDR", category, cls, review,
        manual != null, manual, null, byHand, note,
    )

    private companion object {
        // 2026-12-23 12:10 in UTC+7 is 05:10 UTC.
        const val NOW = 1_798_002_600_000L
        const val DAY = NOW
        const val OFFSET = 7 * 60
    }

    // ---- rows added by hand (SPEC-41) ----

    private fun hand(manual: TxClassification = TxClassification.NORMAL, signed: Long = -3_200_000, note: String? = "Lunch, cash") =
        row(id = "manual-a", manual = manual, cls = manual, signed = signed, category = "Food", byHand = true, note = note)

    /** The same cases as `parseAmount` in `src/lib/moneySummary.test.ts`. */
    private val readable = listOf(
        "32000" to 3_200_000L,
        "32.000" to 3_200_000L,
        "32,000" to 3_200_000L,
        "32 000" to 3_200_000L,
        "  32.000\u00a0" to 3_200_000L,
        "1.234.567" to 123_456_700L,
        "1.234,56" to 123_456L,
        "1,234.56" to 123_456L,
        "32.50" to 3_250L,
        "32,5" to 3_250L,
        "0,05" to 5L,
        "1000000000000" to 100_000_000_000_000L,
    )

    private val unreadable = listOf(
        "", "   ", "0", "0,00", "-5", "+5", "Rp 32.000", "32.0000", "3.2000", "0.500", "1.000,000", "1.000.50",
        "1,000 000", "32 5", "32.", ".5", "1e3", "1000000000000,01",
        // Longer than a Long, and digits that are not ASCII.
        "9".repeat(40), "\u0663\u0662",
    )

    /** The same cases as `groupAmount` and `tidyAmount` in `src/lib/moneySummary.test.ts`. */
    @Test
    fun the_amount_field_groups_as_it_is_typed_in() {
        val cases = File("../../src/lib/amountCases.txt").readLines()
            .filter { it.isNotEmpty() && !it.startsWith("#") }
            .map { it.split(" | ") }
        assertEquals(setOf("keys", "type", "forward", "leave"), cases.map { it[0] }.toSet())
        fun split(marked: String) = AmountField(marked.replace("^", ""), marked.indexOf('^'))
        fun marked(f: AmountField) = f.text.substring(0, f.cursor) + "^" + f.text.substring(f.cursor)
        for (c in cases) {
            val name = c.joinToString(" | ")
            when (c[0]) {
                "leave" -> assertEquals(name, c[2], tidyAmount(c[1]))
                "keys" -> {
                    var field = AmountField("", 0)
                    for (key in c[1]) {
                        val typed = field.text.substring(0, field.cursor) + key + field.text.substring(field.cursor)
                        field = groupAmount(field.text, typed, field.cursor + 1)
                    }
                    assertEquals(name, c[2], marked(field))
                }
                else -> {
                    val edit = split(c[2])
                    assertEquals(name, c[3], marked(groupAmount(split(c[1]).text, edit.text, edit.cursor, c[0] == "forward")))
                }
            }
        }
    }

    @Test
    fun a_typed_amount_is_read_the_same_whatever_the_language_of_the_phone() {
        val before = Locale.getDefault()
        try {
            for (locale in listOf(Locale.forLanguageTag("id-ID"), Locale.US, Locale.forLanguageTag("ar-EG"))) {
                Locale.setDefault(locale)
                for ((text, minor) in readable) assertEquals(text, minor, parseAmount(text))
                for (text in unreadable) assertNull(text, parseAmount(text))
                for (minor in listOf(5L, 3_250L, 3_200_000L, 123_456L)) {
                    assertEquals(minor, parseAmount(amountText(minor)))
                    assertEquals(minor, parseAmount(plainAmount(minor, 2, "USD")))
                }
                assertEquals("32000", amountText(3_200_000))
                assertEquals("32.50", amountText(3_250))
                assertEquals("0.05", amountText(5))
            }
        } finally {
            Locale.setDefault(before)
        }
    }

    private fun draft() = newDraft("manual-n", "IDR", NOW).copy(amount = "32.000", category = " Food ")

    @Test
    fun a_new_sheet_starts_as_money_out_now_in_the_currency_on_screen() {
        val d = newDraft("manual-n", "USD", NOW)
        assertTrue(d.isNew && d.out)
        assertEquals(listOf("manual-n", "", "USD", "", ""), listOf(d.id, d.amount, d.currency, d.category, d.note))
        assertEquals(NOW, d.timestampMs)
        assertEquals("IDR", newDraft("manual-n", null, NOW).currency)
    }

    @Test
    fun a_new_sheet_becomes_a_put_with_the_note_always_said() {
        assertEquals(
            MoneyOp.Put(ManualTx("manual-n", TxDirection.OUT, 3_200_000, "IDR", "Food", "", NOW)),
            putOp(draft()),
        )
        assertEquals(TxDirection.IN, (putOp(draft().copy(out = false)) as MoneyOp.Put).tx.direction)
        assertEquals("cash", (putOp(draft().copy(note = " cash ")) as MoneyOp.Put).tx.note)
        assertNull(putOp(draft().copy(amount = "3x")))
    }

    @Test
    fun an_edited_row_keeps_its_id_and_time() {
        val d = editDraft(hand())
        assertFalse(d.isNew)
        assertEquals(listOf("manual-a", "32,000", "IDR", "Food", "Lunch, cash"), listOf(d.id, d.amount, d.currency, d.category, d.note))
        assertEquals(
            MoneyOp.Put(ManualTx("manual-a", TxDirection.OUT, 3_200_000, "IDR", "Food", "Lunch, cash", NOW)),
            putOp(d),
        )
        assertFalse(editDraft(hand(signed = 3_250)).out)
        assertEquals("32.50", editDraft(hand(signed = 3_250)).amount)
        assertEquals("", editDraft(hand(note = null)).note)
    }

    @Test
    fun each_thing_that_is_wrong_is_said_apart_and_without_the_value() {
        val one = TransactionRetention.ONE_YEAR
        fun errors(d: ManualDraft, r: TransactionRetention = one) = draftErrors(d, r, NOW)
        assertTrue(errors(draft()).isEmpty())
        assertEquals("Enter an amount above zero, like 32000 or 32.50.", errors(draft().copy(amount = "12,3456"))[DraftField.Amount])
        assertEquals("Use three letters, like IDR.", errors(draft().copy(currency = "Rp"))[DraftField.Currency])
        assertEquals("Add a category.", errors(draft().copy(category = "  "))[DraftField.Category])
        assertNull(errors(draft().copy(category = "\uD83C\uDF5C".repeat(64)))[DraftField.Category])
        assertEquals("Use at most 64 characters.", errors(draft().copy(category = "c".repeat(65)))[DraftField.Category])
        assertNull(errors(draft().copy(note = "n".repeat(200)))[DraftField.Note])
        assertEquals("Use at most 200 characters on one line.", errors(draft().copy(note = "n".repeat(201)))[DraftField.Note])
        assertEquals("Use at most 200 characters on one line.", errors(draft().copy(note = "a\nb"))[DraftField.Note])

        val day = 86_400_000L
        assertNull(errors(draft().copy(timestampMs = NOW - 365 * day))[DraftField.Time])
        val old = draft().copy(timestampMs = NOW - 365 * day - 1)
        assertEquals("Older than the time you keep transactions.", errors(old)[DraftField.Time])
        assertNull(errors(old, TransactionRetention.TWO_YEARS)[DraftField.Time])
        assertNull(errors(old, TransactionRetention.FOREVER)[DraftField.Time])
        assertNull(errors(draft().copy(timestampMs = NOW + day))[DraftField.Time])
        assertEquals("Choose a time at most one day ahead.", errors(draft().copy(timestampMs = NOW + day + 1))[DraftField.Time])
    }

    @Test
    fun a_draft_survives_being_put_away_and_brought_back() {
        for (d in listOf(draft(), editDraft(hand(manual = TxClassification.TRANSFER)), draft().copy(out = false, note = "x"))) {
            assertEquals(d, draftOf(d.toList()))
        }
    }

    @Test
    fun undo_of_a_delete_is_a_new_id_with_the_same_values_and_the_same_choice() {
        val put = MoneyOp.Put(ManualTx("manual-b", TxDirection.OUT, 3_200_000, "IDR", "Food", "Lunch, cash", NOW))
        assertEquals(listOf(put), undoDeleteOps(editDraft(hand()), "manual-b"))
        assertEquals(
            listOf(put, MoneyOp.Classify("manual-b", TxClassification.TRANSFER)),
            undoDeleteOps(editDraft(hand(manual = TxClassification.TRANSFER)), "manual-b"),
        )
    }

    @Test
    fun a_row_added_by_hand_has_no_automatic_choice_and_starts_at_normal() {
        val choices = classChoices(hand())
        assertEquals(4, choices.size)
        assertFalse(choices.any { it.value == null })
        assertEquals(TxClassification.NORMAL, choices.single { it.selected }.value)
        assertEquals(4, classChoices(hand(manual = TxClassification.TRANSFER)).size)
    }

    @Test
    fun a_row_added_by_hand_is_named_by_its_category_and_says_its_note() {
        val v = rowView(hand(), NOW, OFFSET, emptySet())
        assertEquals("Food", v.title)
        assertEquals("Today 12:10 \u00b7 Added by hand \u00b7 Lunch, cash", v.subtitle)
        assertEquals("Food, minus 32,000 rupiah, Added by hand, Lunch, cash, Today 12:10", v.description)
        assertNull(v.tag)
        assertEquals("Today 12:10 \u00b7 Added by hand", rowView(hand(note = ""), NOW, OFFSET, emptySet()).subtitle)
    }

    @Test
    fun the_pickers_move_the_day_and_the_time_in_the_phones_zone() {
        val zone = ZoneId.of("Asia/Jakarta")
        // 05:10 UTC is 12:10 there; 00:30 local is still the day before in UTC.
        val early = withTime(NOW, 0, 30, zone)
        assertEquals("00:30", Instant.ofEpochMilli(early).atZone(zone).toLocalTime().toString())
        assertEquals(pickerDay(NOW, zone), pickerDay(early, zone))
        val day = 86_400_000L
        assertEquals(early - 3 * day, withDay(early, pickerDay(early, zone) - 3 * day, zone))
        assertEquals(0L, pickerDay(NOW, zone) % day)
    }

    @Test
    fun an_undo_that_is_kept_in_memory_only_still_gets_its_choice_back() {
        val ops = undoDeleteOps(editDraft(hand(manual = TxClassification.TRANSFER)), "manual-b")
        fun run(vararg results: HandResult): Pair<Int, HandResult> {
            var sent = 0
            val last = runBlocking { applyUndo(ops) { results[sent++] } }
            return sent to last
        }
        assertEquals(2 to HandResult.Saved, run(HandResult.Saved, HandResult.Saved))
        assertEquals(2 to HandResult.Unsaved, run(HandResult.Unsaved, HandResult.Saved))
        assertEquals(2 to HandResult.Unsaved, run(HandResult.Saved, HandResult.Unsaved))
        assertEquals(1 to HandResult.Full, run(HandResult.Full))
    }

    @Test
    fun each_reason_the_book_has_for_no_is_said_apart() {
        val said = listOf(HandResult.Full, HandResult.NoBook, HandResult.Unsaved, HandResult.Refused).map(::handProblem)
        assertEquals(4, said.toSet().size)
        assertTrue(said[0].startsWith("The book is full"))
    }

    // ---- the four choices ----

    @Test
    fun the_four_choices_map_to_the_four_classes_in_the_order_of_the_mockup() {
        val choices = classChoices(row())
        assertEquals(
            listOf("Count normally", "Transfer between my accounts", "Debt payment", "Leave out"),
            choices.map { it.label },
        )
        assertEquals(
            listOf(TxClassification.NORMAL, TxClassification.TRANSFER, TxClassification.DEBT_PAYMENT, TxClassification.IGNORED),
            choices.map { it.value },
        )
    }

    @Test
    fun automatic_is_offered_only_after_the_user_has_chosen() {
        assertFalse(classChoices(row()).any { it.value == null })
        val after = classChoices(row(manual = TxClassification.TRANSFER, cls = TxClassification.TRANSFER))
        assertEquals(1, after.count { it.value == null })
        assertEquals("Automatic", after.first { it.value == null }.label)
        assertEquals(TxClassification.TRANSFER, after.single { it.selected }.value)
    }

    @Test
    fun the_selected_choice_is_what_the_row_is_now() {
        assertEquals(TxClassification.NORMAL, classChoices(row()).single { it.selected }.value)
        assertEquals(
            TxClassification.DEBT_PAYMENT,
            classChoices(row(cls = TxClassification.DEBT_PAYMENT)).single { it.selected }.value,
        )
        // A guess nobody has confirmed matches none of the four.
        assertTrue(classChoices(row(cls = TxClassification.POSSIBLE_TRANSFER, review = true)).none { it.selected })
    }

    @Test
    fun a_choice_becomes_the_classify_operation_and_automatic_clears_it() {
        val r = row(manual = TxClassification.IGNORED, cls = TxClassification.IGNORED)
        assertEquals(MoneyOp.Classify("tx1", TxClassification.TRANSFER), classifyOp(r, TxClassification.TRANSFER))
        assertEquals(MoneyOp.Classify("tx1", null), classifyOp(r, null))
    }

    @Test
    fun undo_of_leave_out_restores_what_the_user_had_chosen_before_not_normal() {
        assertEquals(MoneyOp.Classify("tx1", null), undoOp(row()))
        assertEquals(
            MoneyOp.Classify("tx1", TxClassification.DEBT_PAYMENT),
            undoOp(row(manual = TxClassification.DEBT_PAYMENT, cls = TxClassification.DEBT_PAYMENT)),
        )
    }

    @Test
    fun only_leave_out_offers_undo() {
        assertTrue(offersUndo(TxClassification.IGNORED))
        assertFalse(offersUndo(TxClassification.TRANSFER))
        assertFalse(offersUndo(null))
    }

    @Test
    fun a_bill_event_is_dismissed_as_on_the_pc() {
        assertEquals(MoneyOp.Resolve("ev1", null, true), dismissOp(row(id = "ev1", kind = MoneyRowKind.BILL_EVENT)))
    }

    @Test
    fun a_card_nickname_is_set_trimmed_and_cleared_when_empty() {
        val r = row(number = 2u)
        assertEquals(MoneyOp.Nickname("sa_1", "Travel card"), nicknameOp(r, "  Travel card "))
        assertEquals(MoneyOp.Nickname("sa_1", null), nicknameOp(r, "   "))
        assertNull(nicknameOp(row(), "x"))
    }

    @Test
    fun the_pcs_are_mentioned_only_when_one_is_paired() {
        assertEquals("PCs that receive Money get your choice.", choiceNote(pcCount = 2))
        assertNull(choiceNote(pcCount = 0))
    }

    // ---- what a row says ----

    @Test
    fun a_row_names_the_source_the_time_and_the_amount_in_words_too() {
        val v = rowView(row(), NOW, OFFSET, emptySet())
        assertEquals("Sample Wallet", v.title)
        assertEquals("Today 12:10 · Food", v.subtitle)
        assertEquals("\u2212IDR 45,000", v.amount)
        assertEquals("Sample Wallet, minus 45,000 rupiah, Food, Today 12:10", v.description)
        assertNull(v.tag)
    }

    @Test
    fun the_users_name_for_a_source_and_the_card_come_before_the_app() {
        val v = rowView(row(label = "Daily wallet", nickname = "Travel card"), NOW, OFFSET, emptySet())
        assertEquals("Daily wallet", v.title)
        assertEquals("Today 12:10 · Food · Travel card", v.subtitle)
        assertEquals("Card #2", rowView(row(number = 2u), NOW, OFFSET, emptySet()).subtitle.substringAfterLast(" · "))
    }

    @Test
    fun the_class_is_a_word_not_only_a_colour() {
        assertEquals("Possible transfer", rowView(row(cls = TxClassification.POSSIBLE_TRANSFER, review = true), NOW, OFFSET, emptySet()).tag)
        assertEquals("Left out", rowView(row(cls = TxClassification.IGNORED), NOW, OFFSET, emptySet()).tag)
        assertEquals("Transfer", rowView(row(cls = TxClassification.TRANSFER), NOW, OFFSET, emptySet()).tag)
        assertEquals("Debt payment", rowView(row(cls = TxClassification.DEBT_PAYMENT), NOW, OFFSET, emptySet()).tag)
        assertEquals("Large income", rowView(row(signed = 90_000_000), NOW, OFFSET, setOf("tx1")).tag)
    }

    @Test
    fun a_bill_without_an_amount_says_so() {
        val v = rowView(row(id = "ev1", kind = MoneyRowKind.BILL_EVENT, signed = 0, category = ""), NOW, OFFSET, emptySet())
        assertEquals("Amount unknown", v.amount)
        assertEquals("Bill paid", v.tag)
        assertTrue(v.isBill)
        assertTrue(v.description.contains("amount unknown"))
    }

    @Test
    fun a_missing_category_reads_uncategorized() {
        assertEquals("Today 12:10 · Uncategorized", rowView(row(category = ""), NOW, OFFSET, emptySet()).subtitle)
    }

    @Test
    fun the_time_is_today_yesterday_a_weekday_or_a_date() {
        val h = 3_600_000L
        fun sub(at: Long) = rowView(row(at = at), NOW, OFFSET, emptySet()).subtitle.substringBefore(" · ")
        assertEquals("Today 07:10", sub(NOW - 5 * h))
        assertEquals("Yesterday 20:10", sub(NOW - 16 * h))
        // 2026-12-21 is a Monday.
        assertEquals("Mon 12:10", sub(NOW - 2 * 24 * h))
        assertEquals("1 Dec 12:10", sub(NOW - 22 * 24 * h))
    }

    // ---- the period, filters and pages ----

    @Test
    fun the_filters_include_left_out_and_the_review_pill_toggles_the_review_filter() {
        assertEquals(
            listOf("All", "In", "Out", "Transfers", "Debt payment", "Needs review", "Left out"),
            DIRECTION_FILTERS.map { it.label },
        )
        assertEquals(MoneyDirectionFilter.LEFT_OUT, DIRECTION_FILTERS.last().value)
        assertEquals(MoneyDirectionFilter.NEEDS_REVIEW, toggleReview(MoneyDirectionFilter.ALL))
        assertEquals(MoneyDirectionFilter.ALL, toggleReview(MoneyDirectionFilter.NEEDS_REVIEW))
    }

    @Test
    fun the_query_becomes_the_filter_with_the_clock_and_the_time_zone() {
        val q = MoneyQuery(MoneyPeriod.MONTH, "IDR", MoneyDirectionFilter.OUT, "com.example.wallet::src_ewallet_1")
        val f = q.filter(NOW, OFFSET)
        assertEquals(MoneyPeriod.MONTH, f.period)
        assertEquals("IDR", f.currency)
        assertEquals("com.example.wallet::src_ewallet_1", f.source)
        assertEquals(NOW, f.nowMs)
        assertEquals(OFFSET, f.utcOffsetMin)
        assertEquals(listOf("Today", "This week", "This month"), PERIODS.map { it.label })
    }

    @Test
    fun the_currency_is_chosen_only_when_there_is_more_than_one_and_never_summed() {
        assertFalse(showCurrencyChoice(listOf("IDR")))
        assertFalse(showCurrencyChoice(emptyList()))
        assertTrue(showCurrencyChoice(listOf("IDR", "USD")))
        assertEquals("USD", effectiveCurrency("USD", listOf("IDR", "USD")))
        // A currency that is gone falls back to the first one.
        assertEquals("IDR", effectiveCurrency("EUR", listOf("IDR", "USD")))
        assertNull(effectiveCurrency(null, emptyList()))
    }

    @Test
    fun show_more_asks_for_one_extra_row_to_know_whether_there_is_more() {
        assertEquals(PAGE + 1, rowsToAsk(PAGE).toInt())
        assertTrue(hasMore(returned = PAGE + 1, shown = PAGE))
        assertFalse(hasMore(returned = PAGE, shown = PAGE))
        assertEquals(PAGE * 2, nextShown(PAGE))
    }

    // ---- the daily bars ----

    @Test
    fun bars_are_scaled_to_the_biggest_day_and_a_small_amount_stays_visible() {
        val days = listOf(
            DayTotals("2026-12-21", 0, 3_000_000, -3_000_000),
            DayTotals("2026-12-22", 10_000_000, 100, 9_999_900),
            DayTotals("2026-12-23", 0, 0, 0),
        )
        val bars = dailyBars(days, "IDR")
        assertEquals("Mon", bars[0].label)
        assertEquals(0f, bars[0].inFraction, 0f)
        assertEquals(0.3f, bars[0].outFraction, 0.001f)
        assertEquals(1f, bars[1].inFraction, 0f)
        assertTrue(bars[1].outFraction > 0f)
        assertEquals(0f, bars[2].outFraction, 0f)
    }

    @Test
    fun the_bars_are_one_spoken_summary_with_every_day() {
        val days = listOf(
            DayTotals("2026-12-21", 0, 3_000_000, -3_000_000),
            DayTotals("2026-12-22", 10_000_000, 0, 10_000_000),
        )
        assertEquals(
            "Daily in and out, last 2 days. Mon: in 0, out 30,000. Tue: in 100,000, out 0. Amounts in rupiah.",
            barsDescription(days, "IDR"),
        )
    }

    // ---- what the screen shows ----

    @Test
    fun what_is_wrong_comes_before_what_is_empty() {
        fun v(state: MoneyState, access: Boolean = true, sources: Int = 1, any: Boolean = true) =
            moneyView(state, access, sources, any)
        val ready = MoneyState.Ready(false)
        assertEquals(MoneyView.Loading, v(MoneyState.Starting))
        assertEquals(MoneyView.TooNew, v(MoneyState.TooNew, access = false, sources = 0, any = false))
        assertEquals(MoneyView.Unavailable, v(MoneyState.Unavailable, access = false))
        assertEquals(MoneyView.NoSources, v(ready, sources = 0, any = false))
        assertEquals(MoneyView.NoAccess, v(ready, access = false, any = false))
        assertEquals(MoneyView.NoTransactions, v(ready, any = false))
        assertEquals(MoneyView.Content, v(ready))
        // History stays visible without access; the access is a banner then.
        assertEquals(MoneyView.Content, v(ready, access = false))
        assertTrue(accessBanner(ready, access = false, sources = 1))
        assertFalse(accessBanner(ready, access = true, sources = 1))
        assertFalse(accessBanner(ready, access = false, sources = 0))
    }

    @Test
    fun history_with_no_sources_left_is_still_shown() {
        assertEquals(MoneyView.Content, moneyView(MoneyState.Ready(false), true, 0, true))
    }

    @Test
    fun a_set_aside_file_is_announced_until_its_name_is_dismissed() {
        val names = listOf("money.bin.bad-100", "money.bin.bad-200")
        assertEquals(names, unseenSetAside(names, emptySet()))
        assertEquals(listOf("money.bin.bad-200"), unseenSetAside(names, setOf("money.bin.bad-100")))
        assertTrue(unseenSetAside(names, names.toSet()).isEmpty())
        // A later set-aside file is a new notice.
        assertEquals(listOf("money.bin.bad-300"), unseenSetAside(names + "money.bin.bad-300", names.toSet()))
        assertEquals("An older Money file could not be read. It is kept on this phone.", SET_ASIDE_TEXT)
    }

    @Test
    fun the_category_card_shows_the_biggest_few_like_the_pc_does() {
        val all = (1..20).map { uniffi.anyleap_proto.CategoryShare("c$it", (100 - it).toLong(), 1u, 1u) }
        assertEquals(6, topCategories(all).size)
        assertEquals(listOf("c1", "c2", "c3", "c4", "c5", "c6"), topCategories(all).map { it.category })
        assertEquals(2, topCategories(all.take(2)).size)
    }
}
