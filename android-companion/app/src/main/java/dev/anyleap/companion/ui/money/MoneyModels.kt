package dev.anyleap.companion.ui.money

import dev.anyleap.companion.data.MoneyState
import dev.anyleap.companion.platform.HandResult
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.ZoneOffset
import java.time.format.TextStyle
import java.util.Locale
import uniffi.anyleap_proto.DayTotals
import uniffi.anyleap_proto.ManualTx
import uniffi.anyleap_proto.MoneyDirectionFilter
import uniffi.anyleap_proto.MoneyFilter
import uniffi.anyleap_proto.MoneyOp
import uniffi.anyleap_proto.MoneyPeriod
import uniffi.anyleap_proto.MoneyRow
import uniffi.anyleap_proto.MoneyRowKind
import uniffi.anyleap_proto.TransactionRetention
import uniffi.anyleap_proto.TxClassification
import uniffi.anyleap_proto.TxDirection

// ---- the four choices of a transaction ----

class ClassChoice(val label: String, val value: TxClassification?, val selected: Boolean)

/** The mockup's four choices; "Automatic" only once the user has chosen (`manualClass` is set), never for a row added by hand. */
fun classChoices(row: MoneyRow): List<ClassChoice> {
    val chosen = row.manualClass
    val now = chosen ?: row.classification
    val four = listOf(
        "Count normally" to TxClassification.NORMAL,
        "Transfer between my accounts" to TxClassification.TRANSFER,
        "Debt payment" to TxClassification.DEBT_PAYMENT,
        "Leave out" to TxClassification.IGNORED,
    ).map { (label, value) -> ClassChoice(label, value, value == now) }
    // A row added by hand starts at "normal"; "Automatic" would only say the same.
    return if (chosen != null && !row.byHand) four + ClassChoice("Automatic", null, false) else four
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
    val source = row.sourceLabel?.takeIf { it.isNotBlank() } ?: row.appLabel
    val time = formatWhen(row.timestampMs, nowMs, offsetMin)
    val account = row.subAccountNickname?.takeIf { it.isNotBlank() } ?: row.subAccountNumber?.let { "Card #$it" }
    val category = if (bill) null else row.category.ifBlank { "Uncategorized" }
    val tag = if (bill) "Bill paid" else classTag(row.classification) ?: if (row.id in largeIds) "Large income" else null
    val unknown = bill && row.signedMinor == 0L
    val amount = if (unknown) "Amount unknown" else formatSigned(row.signedMinor, row.scale.toInt(), row.currency)
    val spoken = if (unknown) "amount unknown" else spokenAmount(row.signedMinor, row.scale.toInt(), row.currency)
    // A row added by hand is named by what it was for; the app's place says where it is from.
    val title = if (row.byHand) category.orEmpty() else source
    val second = if (row.byHand) source else category
    val note = row.note?.takeIf { it.isNotBlank() }
    val subtitle = listOfNotNull(time, second, note, account).joinToString(" · ")
    val description = listOfNotNull(title, spoken, second, note, tag, account, time).joinToString(", ")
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

// ---- rows added by hand (SPEC-41) ----

/** The source filter's key for them, `<package>::<source id>`. */
const val MANUAL_SOURCE = "anyleap.manual::hand"
const val MANUAL_LABEL = "Added by hand"

private const val MAX_TYPED_MINOR = 100_000_000_000_000L
private const val MAX_CATEGORY = 64
private const val MAX_NOTE = 200
private const val DAY_MS = 86_400_000L

// `[0-9]`, not `\d`: on Android that also takes digits of other scripts.
private val TYPED = Regex("([0-9]+|[1-9][0-9]{0,2}([., ])[0-9]{3}(?:\\2[0-9]{3})*)(?:([.,])([0-9]{1,2}))?")

/**
 * An amount as typed, in minor units, by the rules of the PC's `parseAmount`: a mark before exactly
 * three digits groups thousands, one before one or two digits starts the decimals; everything
 * else is null, never guessed. The phone's language has no say.
 */
fun parseAmount(text: String): Long? {
    val typed = text.trim().map { if (it.isWhitespace()) ' ' else it }.joinToString("")
    val found = TYPED.matchEntire(typed) ?: return null
    val (whole, grouping, mark, decimals) = found.destructured
    // "1.000.50" would use one mark for both.
    if (grouping.isNotEmpty() && grouping == mark) return null
    val units = whole.filter { it in '0'..'9' }.toLongOrNull() ?: return null
    if (units > MAX_TYPED_MINOR / 100) return null
    val minor = units * 100 + decimals.padEnd(2, '0').toLong()
    return minor.takeIf { it in 1..MAX_TYPED_MINOR }
}

/** A stored amount (two decimals) as the field shows it; [parseAmount] reads it back. */
fun amountText(minor: Long): String {
    val cents = minor % 100
    return if (cents == 0L) "${minor / 100}" else "${minor / 100}.${cents.toString().padStart(2, '0')}"
}

/** The amount field: its text and where the cursor is. */
data class AmountField(val text: String, val cursor: Int)

/** The amount field after an edit; [AmountField.cursor] stays behind the same digit. */
fun groupAmount(before: String, text: String, cursor: Int, forward: Boolean = false): AmountField {
    if (!text.all { it in '0'..'9' || it == ',' }) return AmountField(text, cursor)
    var next = text
    var at = cursor
    val ours = before == grouped(noCommas(before))
    // A grouping comma cannot be deleted alone: the digit beside it goes with it.
    if (ours && before.getOrNull(at) == ',' && next == before.removeRange(at, at + 1)) {
        val digit = if (forward) at else at - 1
        if (digit >= 0 && digit < next.length) {
            next = next.removeRange(digit, digit + 1)
            at = digit
        }
    }
    var kept = 0
    while (kept < at && kept < before.length && before[kept] == next[kept]) kept++
    val mark = next.lastIndexOf(',')
    val decimal = mark >= 0 && (!ours || ',' in next.substring(kept, at)) && next.length - mark <= 3
    val behind = noCommas(next.substring(0, at)).length
    if (decimal) {
        return AmountField(noCommas(next.substring(0, mark)) + next.substring(mark), behind + if (at > mark) 1 else 0)
    }
    val shown = grouped(noCommas(next))
    var end = 0
    var digits = 0
    while (digits < behind) if (shown[end++] != ',') digits++
    return AmountField(shown, end)
}

/** The amount field once it is left: what can be read is shown as the app writes amounts. */
fun tidyAmount(text: String): String {
    val parts = amountText(parseAmount(text) ?: return text).split('.')
    return grouped(parts[0]) + if (parts.size > 1) ".${parts[1]}" else ""
}

// A number that starts with 0 is left as typed: "0,500" would not be read.
private fun grouped(digits: String) =
    if (digits.firstOrNull() in '1'..'9') digits.reversed().chunked(3).joinToString(",").reversed() else digits

private fun noCommas(text: String) = text.replace(",", "")

/** What the sheet holds. [manualClass] is how the stored row is counted, for an undo. */
data class ManualDraft(
    val id: String,
    val isNew: Boolean,
    val out: Boolean,
    val amount: String,
    val currency: String,
    val category: String,
    val note: String,
    val timestampMs: Long,
    val manualClass: TxClassification? = null,
) {
    /** For the saved state: it keeps what was typed over a rotation and a new process. */
    fun toList(): List<String> = listOf(
        id, isNew.toString(), out.toString(), amount, currency, category, note, timestampMs.toString(), manualClass?.name.orEmpty(),
    )
}

fun draftOf(saved: List<String>) = ManualDraft(
    saved[0], saved[1].toBoolean(), saved[2].toBoolean(), saved[3], saved[4], saved[5], saved[6], saved[7].toLong(),
    TxClassification.entries.firstOrNull { it.name == saved[8] },
)

/** [id] is made once, here, so pressing "Add" twice cannot add two rows. */
fun newDraft(id: String, currency: String?, nowMs: Long) =
    ManualDraft(id, true, true, "", currency ?: "IDR", "", "", nowMs)

fun editDraft(row: MoneyRow) = ManualDraft(
    row.id, false, row.signedMinor < 0, tidyAmount(amountText(kotlin.math.abs(row.signedMinor))), row.currency,
    row.category, row.note.orEmpty(), row.timestampMs, row.manualClass,
)

/** Null while the amount cannot be read. The note is always said, empty when there is none. */
fun putOp(d: ManualDraft): MoneyOp.Put? {
    val minor = parseAmount(d.amount) ?: return null
    val direction = if (d.out) TxDirection.OUT else TxDirection.IN
    return MoneyOp.Put(ManualTx(d.id, direction, minor, d.currency, d.category.trim(), d.note.trim(), d.timestampMs))
}

enum class DraftField { Amount, Currency, Category, Note, Time }

/** What the book would refuse, said field by field and without the value. */
fun draftErrors(d: ManualDraft, retention: TransactionRetention?, nowMs: Long): Map<DraftField, String> {
    val found = LinkedHashMap<DraftField, String>()
    fun length(s: String) = s.codePointCount(0, s.length)
    fun hasControl(s: String) = s.any { it.isISOControl() }
    if (parseAmount(d.amount) == null) found[DraftField.Amount] = "Enter an amount above zero, like 32000 or 32.50."
    if (d.currency.length != 3 || d.currency.any { it !in 'A'..'Z' }) found[DraftField.Currency] = "Use three letters, like IDR."
    val category = d.category.trim()
    when {
        category.isEmpty() -> found[DraftField.Category] = "Add a category."
        length(category) > MAX_CATEGORY || hasControl(category) -> found[DraftField.Category] = "Use at most 64 characters."
    }
    val note = d.note.trim()
    if (length(note) > MAX_NOTE || hasControl(note)) found[DraftField.Note] = "Use at most 200 characters on one line."
    val days = when (retention) {
        TransactionRetention.ONE_YEAR -> 365L
        TransactionRetention.TWO_YEARS -> 730L
        TransactionRetention.FOREVER, null -> null
    }
    if (d.timestampMs < 1000 || days != null && d.timestampMs < nowMs - days * DAY_MS) {
        found[DraftField.Time] = "Older than the time you keep transactions."
    } else if (d.timestampMs > nowMs + DAY_MS) {
        found[DraftField.Time] = "Choose a time at most one day ahead."
    }
    return found
}

/**
 * The deleted [row] again: its id is gone for good, so under [newId], and then counted as the
 * user had chosen, unless that was "normal", where every row by hand starts.
 */
fun undoDeleteOps(row: ManualDraft, newId: String): List<MoneyOp> = listOfNotNull(
    putOp(row.copy(id = newId)),
    row.manualClass?.takeIf { it != TxClassification.NORMAL }?.let { MoneyOp.Classify(newId, it) },
)

/** The day of [timestampMs] as the date picker counts days: midnight UTC. */
fun pickerDay(timestampMs: Long, zone: ZoneId): Long =
    Instant.ofEpochMilli(timestampMs).atZone(zone).toLocalDate().atStartOfDay(ZoneOffset.UTC).toInstant().toEpochMilli()

/** [timestampMs] moved to the picker's day, at the same local time. */
fun withDay(timestampMs: Long, pickerDayMs: Long, zone: ZoneId): Long {
    val day = Instant.ofEpochMilli(pickerDayMs).atZone(ZoneOffset.UTC).toLocalDate()
    return day.atTime(Instant.ofEpochMilli(timestampMs).atZone(zone).toLocalTime()).atZone(zone).toInstant().toEpochMilli()
}

fun withTime(timestampMs: Long, hour: Int, minute: Int, zone: ZoneId): Long =
    Instant.ofEpochMilli(timestampMs).atZone(zone).withHour(hour).withMinute(minute).toInstant().toEpochMilli()

/**
 * Sends the steps of an undo and says what became of them. A step kept in memory only is still in
 * the book, so the next one goes on; anything else stops.
 */
suspend fun applyUndo(ops: List<MoneyOp>, send: suspend (MoneyOp) -> HandResult): HandResult {
    var worst = HandResult.Saved
    for (op in ops) {
        val result = send(op)
        if (result == HandResult.Saved) continue
        worst = result
        if (result != HandResult.Unsaved) break
    }
    return worst
}

/** What to say when the book did not take a row; no value in any of it. */
fun handProblem(result: HandResult): String = when (result) {
    HandResult.Full -> "The book is full, so this was not added. Delete transactions you no longer need."
    HandResult.NoBook -> "Money cannot be opened right now. Try again."
    HandResult.Unsaved -> "Your change could not be saved. It is kept for now."
    HandResult.Gone, HandResult.Refused, HandResult.Saved -> "This could not be read. Check what you typed."
}
