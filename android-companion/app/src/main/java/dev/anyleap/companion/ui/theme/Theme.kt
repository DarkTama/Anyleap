package dev.anyleap.companion.ui.theme

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

fun rgb(value: Long) = Color(0xFF000000L or value)

private val scheme = darkColorScheme(
    primary = rgb(InkGold.GOLD_400),
    onPrimary = rgb(InkGold.INK_950),
    secondaryContainer = rgb(InkGold.INK_800),
    onSecondaryContainer = rgb(InkGold.TEXT_STRONG),
    background = rgb(InkGold.INK_950),
    onBackground = rgb(InkGold.TEXT),
    surface = rgb(InkGold.INK_950),
    onSurface = rgb(InkGold.TEXT_STRONG),
    onSurfaceVariant = rgb(InkGold.TEXT_MUTED),
    surfaceContainerLow = rgb(InkGold.INK_900),
    surfaceContainer = rgb(InkGold.INK_900),
    surfaceContainerHigh = rgb(InkGold.INK_800),
    surfaceContainerHighest = rgb(InkGold.INK_800),
    outline = rgb(InkGold.INK_700),
    outlineVariant = rgb(InkGold.INK_700),
    error = rgb(InkGold.DANGER),
    // Snackbars: a raised ink surface with gold actions (the defaults are light with purple).
    inverseSurface = rgb(InkGold.INK_700),
    inverseOnSurface = rgb(InkGold.TEXT_STRONG),
    inversePrimary = rgb(InkGold.GOLD_400),
)

/** Dark only, like the desktop. */
@Composable
fun AnyLeapTheme(content: @Composable () -> Unit) = MaterialTheme(colorScheme = scheme, content = content)
