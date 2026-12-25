package dev.anyleap.companion.ui.money

import dev.anyleap.companion.data.MoneyState
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneOffset
import java.time.format.TextStyle
import java.util.Locale
import uniffi.anyleap_proto.DayTotals
import uniffi.anyleap_proto.MoneyDirectionFilter
import uniffi.anyleap_proto.MoneyFilter
import uniffi.anyleap_proto.MoneyOp
import uniffi.anyleap_proto.MoneyPeriod
import uniffi.anyleap_proto.MoneyRow
import uniffi.anyleap_proto.MoneyRowKind
import uniffi.anyleap_proto.TxClassification

// ---- the four choices of a transaction ----

class ClassChoice(val label: String, val value: TxClassification?, val selected: Boolean)

/** The mockup's four choices; "Automatic" only once the user has chosen (`manualClass` is set). */
fun classChoices(row: MoneyRow): List<ClassChoice> {
    val chosen = row.manualClass
    val now = chosen ?: row.classification
    val four = listOf(
        "Count normally" to TxClassification.NORMAL,
        "Transfer between my accounts" to TxClassification.TRANSFER,
        "Debt payment" to TxClassification.DEBT_PAYMENT,
        "Leave out" to TxClassification.IGNORED,
    ).map { (label, value) -> ClassChoice(label, value, value == now) }
    return if (chosen != null) four + ClassChoice("Automatic", null, false) else four
}

fun classifyOp(row: MoneyRow, value: TxClassification?) = MoneyOp.Classify(row.id, value)

/** Back to what the user had chosen before, which may be nothing (automatic): not simply "normal". */
fun undoOp(row: MoneyRow) = MoneyOp.Classify(row.id, row.manualClass)

fun offersUndo(value: TxClassification?) = value == TxClassification.IGNORED

fun dismissOp(row: MoneyRow) = MoneyOp.Resolve(row.id, null, true)

/** Null for a row without a card or account. An empty name clears it. */
fun nicknameOp(row: MoneyRow, text: String): MoneyOp? {
    val key = row.subAccount ?: return null
    return MoneyOp.Nickname(key, text.trim().ifEmpty { null })
}

fun choiceNote(pcCount: Int): String? = if (pcCount > 0) "PCs that receive Money get your choice." else null

// ---- what a row says ----

class RowView(
    val id: String,
    val title: String,
    val subtitle: String,
    val amount: String,
    val description: String,
    val tag: String?,
    val isBill: Boolean,
)

private fun classTag(c: TxClassification): String? = when (c) {
    TxClassification.NORMAL -> null
    TxClassification.TRANSFER -> "Transfer"
    TxClassification.POSSIBLE_TRANSFER -> "Possible transfer"
    TxClassification.DEBT_PAYMENT -> "Debt payment"
    TxClassification.REPAYMENT_RECEIVED -> "Repayment received"
    TxClassification.IGNORED -> "Left out"
}

fun rowView(row: MoneyRow, nowMs: Long, offsetMin: Int, largeIds: Set<String>): RowView {
    val bill = row.kind == MoneyRowKind.BILL_EVENT
    val title = row.sourceLabel?.takeIf { it.isNotBlank() } ?: row.appLabel
    val time = formatWhen(row.timestampMs, nowMs, offsetMin)
    val account = row.subAccountNickname?.takeIf { it.isNotBlank() } ?: row.subAccountNumber?.let { "Card #$it" }
    val category = if (bill) null else row.category.ifBlank { "Uncategorized" }
    val tag = if (bill) "Bill paid" else classTag(row.classification) ?: if (row.id in largeIds) "Large income" else null
    val unknown = bill && row.signedMinor == 0L
    val amount = if (unknown) "Amount unknown" else formatSigned(row.signedMinor, row.scale.toInt(), row.currency)
    val spoken = if (unknown) "amount unknown" else spokenAmount(row.signedMinor, row.scale.toInt(), row.currency)
    val subtitle = listOfNotNull(time, category, account).joinToString(" · ")
    val description = listOfNotNull(title, spoken, category, tag, account, time).joinToString(", ")
    return RowView(row.id, title, subtitle, amount, description, tag, bill)
}

/** "Today 12:10", "Yesterday 20:10", "Mon 12:10" within the last week, else "1 Dec 12:10". */
fun formatWhen(atMs: Long, nowMs: Long, offsetMin: Int): String {
    val zone = ZoneOffset.ofTotalSeconds(offsetMin * 60)
    val at = Instant.ofEpochMilli(atMs).atZone(zone)
    val today = Instant.ofEpochMilli(nowMs).atZone(zone).toLocalDate()
    val hm = "%02d:%02d".format(at.hour, at.minute)
    val days = today.toEpochDay() - at.toLocalDate().toEpochDay()
    return when {
        days == 0L -> "Today $hm"
        days == 1L -> "Yesterday $hm"
        days in 2..6 -> "${at.dayOfWeek.getDisplayName(TextStyle.SHORT, Locale.ENGLISH)} $hm"
        else -> {
            val month = at.month.getDisplayName(TextStyle.SHORT, Locale.ENGLISH)
            val year = if (at.year == today.year) "" else " ${at.year}"
            "${at.dayOfMonth} $month$year $hm"
        }
    }
}

// ---- the query, filters and pages ----

class PeriodOption(val label: String, val value: MoneyPeriod)
class DirectionOption(val label: String, val value: MoneyDirectionFilter)

val PERIODS = listOf(
    PeriodOption("Today", MoneyPeriod.TODAY),
    PeriodOption("This week", MoneyPeriod.WEEK),
    PeriodOption("This month", MoneyPeriod.MONTH),
)

val DIRECTION_FILTERS = listOf(
    DirectionOption("All", MoneyDirectionFilter.ALL),
    DirectionOption("In", MoneyDirectionFilter.IN),
    DirectionOption("Out", MoneyDirectionFilter.OUT),
    DirectionOption("Transfers", MoneyDirectionFilter.TRANSFERS),
    DirectionOption("Debt payment", MoneyDirectionFilter.DEBT_PAYMENT),
    DirectionOption("Needs review", MoneyDirectionFilter.NEEDS_REVIEW),
    DirectionOption("Left out", MoneyDirectionFilter.LEFT_OUT),
)

fun toggleReview(d: MoneyDirectionFilter) =
    if (d == MoneyDirectionFilter.NEEDS_REVIEW) MoneyDirectionFilter.ALL else MoneyDirectionFilter.NEEDS_REVIEW

data class MoneyQuery(
    val period: MoneyPeriod = MoneyPeriod.WEEK,
    val currency: String? = null,
    val direction: MoneyDirectionFilter = MoneyDirectionFilter.ALL,
    /** `<package>::<source id>`. */
    val source: String? = null,
) {
    fun filter(nowMs: Long, offsetMin: Int) = MoneyFilter(period, direction, currency, source, nowMs, offsetMin)
}

/** The totals are for one currency; choosing is only needed when there are several. */
fun showCurrencyChoice(currencies: List<String>) = currencies.size > 1

fun effectiveCurrency(chosen: String?, all: List<String>): String? = if (chosen != null && chosen in all) chosen else all.firstOrNull()

const val PAGE = 20

/** One more than shown, to learn whether "Show more" has anything behind it. */
fun rowsToAsk(shown: Int): UInt = (shown + 1).toUInt()

fun hasMore(returned: Int, shown: Int) = returned > shown

fun nextShown(shown: Int) = shown + PAGE

// ---- the daily bars ----

class Bar(val label: String, val inFraction: Float, val outFraction: Float)

private fun weekday(dateKey: String): String =
    LocalDate.parse(dateKey).dayOfWeek.getDisplayName(TextStyle.SHORT, Locale.ENGLISH)

fun dailyBars(days: List<DayTotals>, @Suppress("UNUSED_PARAMETER") currency: String): List<Bar> {
    val top = days.maxOfOrNull { maxOf(it.inMinor, it.outMinor) }?.takeIf { it > 0 } ?: 1L
    // A small amount stays visible.
    fun frac(v: Long) = if (v <= 0) 0f else (v.toFloat() / top).coerceIn(0.04f, 1f)
    return days.map { Bar(weekday(it.dateKey), frac(it.inMinor), frac(it.outMinor)) }
}

/** One spoken summary for the whole chart: a screen reader cannot read bars. */
fun barsDescription(days: List<DayTotals>, currency: String): String {
    val each = days.joinToString(" ") {
        "${weekday(it.dateKey)}: in ${plainAmount(it.inMinor, MONEY_SCALE, currency)}, out ${plainAmount(it.outMinor, MONEY_SCALE, currency)}."
    }
    val n = days.size
    return "Daily in and out, last $n ${if (n == 1) "day" else "days"}. $each Amounts in ${currencyName(currency)}."
}

// ---- what the screen shows ----

enum class MoneyView { Loading, TooNew, Unavailable, NoSources, NoAccess, NoTransactions, Content }

fun moneyView(state: MoneyState, notificationAccess: Boolean, sourceCount: Int, hasTransactions: Boolean): MoneyView =
    when (state) {
        MoneyState.Starting -> MoneyView.Loading
        MoneyState.TooNew -> MoneyView.TooNew
        MoneyState.Unavailable -> MoneyView.Unavailable
        is MoneyState.Ready -> when {
            hasTransactions -> MoneyView.Content
            sourceCount == 0 -> MoneyView.NoSources
            !notificationAccess -> MoneyView.NoAccess
            else -> MoneyView.NoTransactions
        }
    }

/** With history on screen, a missing notification access is a banner instead of a whole state. */
fun accessBanner(state: MoneyState, access: Boolean, sources: Int) = state is MoneyState.Ready && !access && sources > 0

const val SET_ASIDE_TEXT = "An older Money file could not be read. It is kept on this phone."

fun unseenSetAside(names: List<String>, dismissed: Set<String>): List<String> = names.filter { it !in dismissed }

/** The card lists the biggest few, like the PC; the share of each is still of the whole. */
const val CATEGORY_ROWS = 6

fun topCategories(all: List<uniffi.anyleap_proto.CategoryShare>) = all.take(CATEGORY_ROWS)
