package dev.anyleap.companion.ui.money

import java.math.BigDecimal
import java.math.RoundingMode
import uniffi.anyleap_proto.LargeIncomeLimit
import uniffi.anyleap_proto.MoneySourceConfig
import uniffi.anyleap_proto.MoneySourceType
import uniffi.anyleap_proto.TransactionRetention

/**
 * The source types, their labels and rule templates, the way ids and names are made, and the
 * limits equal `src/lib/notificationStorage.ts` and the Money part of `GeneralSection.tsx`.
 * MoneySourcesModelTest reads those files and fails when they differ.
 */
class SourceKind(val type: MoneySourceType, val web: String, val label: String, val template: String, val templateLabel: String)

val SOURCE_KINDS = listOf(
    SourceKind(MoneySourceType.BANK, "bank", "Bank", "generic_bank", "Generic bank"),
    SourceKind(MoneySourceType.EWALLET, "ewallet", "E-wallet", "generic_ewallet", "Generic e-wallet"),
    SourceKind(MoneySourceType.PAYLATER, "paylater", "Paylater", "generic_paylater", "Generic paylater"),
    SourceKind(MoneySourceType.CREDIT_CARD, "credit_card", "Credit card", "generic_credit_card", "Generic credit card"),
)

fun kindOf(type: MoneySourceType) = SOURCE_KINDS.first { it.type == type }

const val DEFAULT_WINDOW_MINUTES = 15
val WINDOW_RANGE = 1..60

/** The first free `src_<type>_<n>` among the app's own sources. */
fun newSourceId(existing: List<MoneySourceConfig>, type: MoneySourceType): String {
    val used = existing.mapTo(HashSet()) { it.id }
    var idx = 1
    while ("src_${kindOf(type).web}_$idx" in used) idx++
    return "src_${kindOf(type).web}_$idx"
}

/**
 * Adds one source per type. Without a name each is "<app> <type>", as on the PC; an own name is the
 * name of a single source, and the prefix when several types are added together.
 */
fun addSources(existing: List<MoneySourceConfig>, appLabel: String, types: List<MoneySourceType>, name: String?): List<MoneySourceConfig> {
    val own = name?.trim()?.takeIf { it.isNotEmpty() }
    var all = existing
    for (type in types) {
        val kind = kindOf(type)
        val label = when {
            own == null -> "$appLabel ${kind.label}"
            types.size == 1 -> own
            else -> "$own ${kind.label}"
        }
        all = all + MoneySourceConfig(newSourceId(all, type), type, kind.template, true, label)
    }
    return all
}

fun renameSource(sources: List<MoneySourceConfig>, id: String, name: String): List<MoneySourceConfig> =
    sources.map { if (it.id == id) it.copy(label = name.trim().ifEmpty { null }) else it }

fun switchSource(sources: List<MoneySourceConfig>, id: String, on: Boolean): List<MoneySourceConfig> =
    sources.map { if (it.id == id) it.copy(enabled = on) else it }

fun removeSource(sources: List<MoneySourceConfig>, id: String): List<MoneySourceConfig> = sources.filter { it.id != id }

const val REMOVE_SOURCE_NOTE = "Its past transactions stay on this phone. Nothing new is read from this app for it."

fun sourceKey(pkg: String, sourceId: String) = "$pkg::$sourceId"

// ---- how long transactions are kept ----

val RETENTIONS = listOf(
    TransactionRetention.ONE_YEAR to "1 year",
    TransactionRetention.TWO_YEARS to "2 years",
    TransactionRetention.FOREVER to "Forever",
)

fun retentionLabel(r: TransactionRetention) = RETENTIONS.first { it.first == r }.second

private fun rank(r: TransactionRetention) = RETENTIONS.indexOfFirst { it.first == r }

fun shortens(current: TransactionRetention, next: TransactionRetention) = rank(next) < rank(current)

/**
 * Said in the confirmation. The core removes old transactions when it next saves one, so the text
 * does not claim that it happens at once.
 */
fun shortenText(next: TransactionRetention) =
    "Transactions older than ${retentionLabel(next)} are deleted from this phone, starting with the next transaction it saves. " +
        "This cannot be undone."

// ---- the matching window and the large-income limit ----

fun parseWindow(text: String): Int? = text.trim().toIntOrNull()?.takeIf { it in WINDOW_RANGE }

/** Typed in the amounts you see (no minor units); stored as minor units with two decimals. Null: off. */
fun limitFromText(text: String): Long? {
    val clean = text.filter { !it.isWhitespace() && it != ',' }
    val value = clean.toBigDecimalOrNull()?.setScale(MONEY_SCALE, RoundingMode.HALF_UP) ?: return null
    if (value.signum() <= 0) return null
    return runCatching { value.movePointRight(MONEY_SCALE).longValueExact() }.getOrNull()
}

/** What a typed limit will mark, in the app's own amount format; null while it is empty or invalid. */
fun limitHint(text: String, currency: String): String? {
    val minor = limitFromText(text) ?: return null
    return "Marks income of ${formatAmount(minor, MONEY_SCALE, currency)} or more."
}

fun limitText(minor: Long): String {
    val value = BigDecimal.valueOf(minor, MONEY_SCALE).stripTrailingZeros().let { if (it.scale() < 0) it.setScale(0) else it }
    val text = value.toPlainString()
    val grouped = text.substringBefore('.').reversed().chunked(3).joinToString(",").reversed()
    return if ('.' in text) grouped + "." + text.substringAfter('.') else grouped
}

fun withLimit(limits: List<LargeIncomeLimit>, currency: String, minor: Long?): List<LargeIncomeLimit> {
    val rest = limits.filter { it.currency != currency }
    val replaced = if (minor == null) rest else limits.map { if (it.currency == currency) LargeIncomeLimit(currency, minor) else it }
        .let { if (limits.any { l -> l.currency == currency }) it else rest + LargeIncomeLimit(currency, minor) }
    return if (minor == null) rest else replaced
}

/** Currencies of the book and those with a limit already, so a limit never becomes unreachable. */
fun limitCurrencies(bookCurrencies: List<String>, limits: List<LargeIncomeLimit>): List<String> =
    (bookCurrencies + limits.map { it.currency }).distinct().sorted()
