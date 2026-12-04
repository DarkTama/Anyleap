package dev.anyleap.companion

import dev.anyleap.companion.ui.theme.InkGold
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Test

class ThemeTokensTest {
    @Test
    fun theme_matches_the_desktop_css_tokens() {
        // Unit tests run with android-companion/app as the working directory.
        val root = File("../../src/index.css").readText().substringAfter(":root {").substringBefore("}")
        val css = Regex("--([a-z0-9-]+):\\s*#([0-9A-Fa-f]{6});").findAll(root)
            .associate { it.groupValues[1] to it.groupValues[2].toLong(16) }
        assertEquals(css, InkGold.tokens)
    }
}
