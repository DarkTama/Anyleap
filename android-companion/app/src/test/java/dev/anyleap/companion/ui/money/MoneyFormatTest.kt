package dev.anyleap.companion.ui.money

import org.junit.Assert.assertEquals
import org.junit.Test

/** Made-up amounts. The figures follow `formatMinorAmount` of the desktop. */
class MoneyFormatTest {
    @Test
    fun a_whole_amount_of_a_zero_decimal_currency_drops_the_decimals() {
        assertEquals("IDR 45,000", formatAmount(4_500_000, 2, "IDR"))
        assertEquals("IDR 45,000.50", formatAmount(4_500_050, 2, "idr"))
    }

    @Test
    fun other_currencies_keep_two_decimals_and_scale_zero_has_none() {
        assertEquals("USD 12.50", formatAmount(1_250, 2, "USD"))
        assertEquals("USD 12.00", formatAmount(1_200, 2, "USD"))
        assertEquals("JPY 1,200", formatAmount(1_200, 0, "JPY"))
        assertEquals("USD 1,234,567.89", formatAmount(123_456_789, 2, "USD"))
    }

    @Test
    fun the_sign_is_a_real_minus_and_a_zero_has_none() {
        assertEquals("\u2212IDR 45,000", formatSigned(-4_500_000, 2, "IDR"))
        assertEquals("+IDR 250,000", formatSigned(25_000_000, 2, "IDR"))
        assertEquals("IDR 0", formatSigned(0, 2, "IDR"))
    }

    @Test
    fun a_screen_reader_hears_the_direction_in_words_and_the_currency_by_name() {
        assertEquals("minus 45,000 rupiah", spokenAmount(-4_500_000, 2, "IDR"))
        assertEquals("plus 250,000 rupiah", spokenAmount(25_000_000, 2, "IDR"))
        assertEquals("minus 12.50 US dollars", spokenAmount(-1_250, 2, "USD"))
        assertEquals("0 rupiah", spokenAmount(0, 2, "IDR"))
    }

    @Test
    fun an_unknown_currency_is_read_by_its_code() {
        assertEquals("plus 5.00 XYZ", spokenAmount(500, 2, "XYZ"))
        assertEquals("plus 5.00 ???", spokenAmount(500, 2, "???"))
    }

    @Test
    fun the_largest_amount_does_not_overflow() {
        assertEquals("USD 92,233,720,368,547,758.07", formatAmount(Long.MAX_VALUE, 2, "USD"))
        formatAmount(Long.MIN_VALUE, 2, "USD")
    }
}
