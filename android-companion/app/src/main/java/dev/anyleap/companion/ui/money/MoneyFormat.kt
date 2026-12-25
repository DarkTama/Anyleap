package dev.anyleap.companion.ui.money

import java.math.BigDecimal
import java.math.RoundingMode

/** Like the desktop's `formatMinorAmount`: the currency code first, en-US grouping, no decimals for a whole amount of these. */
private val ZERO_DECIMAL = setOf("IDR", "JPY", "KRW", "VND")
const val MINUS = "\u2212"

/** The parse gives two decimals; the daily totals carry no scale of their own. */
const val MONEY_SCALE = 2

/** The number alone, without sign or currency. */
fun plainAmount(minor: Long, scale: Int, currency: String): String {
    val places = scale.coerceAtLeast(0)
    val abs = BigDecimal.valueOf(minor).abs().movePointLeft(places)
    val whole = abs.remainder(BigDecimal.ONE).signum() == 0
    val decimals = if (whole && currency.uppercase() in ZERO_DECIMAL) 0 else minOf(2, places)
    val text = abs.setScale(decimals, RoundingMode.HALF_UP).toPlainString()
    val integer = text.substringBefore('.')
    val grouped = integer.reversed().chunked(3).joinToString(",").reversed()
    return if ('.' in text) grouped + "." + text.substringAfter('.') else grouped
}

fun formatAmount(minor: Long, scale: Int, currency: String): String =
    "${currency.uppercase()} ${plainAmount(minor, scale, currency)}"

/** A plus for money in and a real minus for money out; none for zero. */
fun formatSigned(minor: Long, scale: Int, currency: String): String {
    val sign = if (minor > 0) "+" else if (minor < 0) MINUS else ""
    return sign + formatAmount(minor, scale, currency)
}

private val NAMES = mapOf(
    "IDR" to "rupiah", "USD" to "US dollars", "EUR" to "euros", "SGD" to "Singapore dollars",
    "MYR" to "ringgit", "JPY" to "yen", "GBP" to "pounds", "AUD" to "Australian dollars",
)

fun currencyName(currency: String): String = NAMES[currency.uppercase()] ?: currency.uppercase()

/** What a screen reader says: "minus 45,000 rupiah", never the sign alone. */
fun spokenAmount(minor: Long, scale: Int, currency: String): String {
    val sign = if (minor > 0) "plus " else if (minor < 0) "minus " else ""
    return "$sign${plainAmount(minor, scale, currency)} ${currencyName(currency)}"
}
