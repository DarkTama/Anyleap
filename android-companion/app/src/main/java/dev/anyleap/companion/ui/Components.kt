package dev.anyleap.companion.ui

import androidx.annotation.DrawableRes
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.dp
import dev.anyleap.companion.R
import dev.anyleap.companion.ui.theme.InkGold
import dev.anyleap.companion.ui.theme.rgb

/** The flat Ink card with a hairline border used by every screen. */
@Composable
fun InkCard(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    Surface(
        modifier = modifier.fillMaxWidth(),
        color = rgb(InkGold.INK_900),
        shape = RoundedCornerShape(16.dp),
        border = BorderStroke(1.dp, rgb(InkGold.INK_700)),
    ) {
        Column(Modifier.padding(horizontal = 14.dp, vertical = 12.dp), Arrangement.spacedBy(6.dp), content = content)
    }
}

@Composable
fun LineIcon(@DrawableRes id: Int, modifier: Modifier = Modifier) =
    Icon(painterResource(id), contentDescription = null, modifier = modifier.size(20.dp))

@Composable
fun Muted(text: String, modifier: Modifier = Modifier) =
    Text(text, modifier, MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)

/** A small status chip; [ink] and [fill] carry its meaning together with the text. */
@Composable
fun Chip(text: String, ink: Long, fill: Long, @DrawableRes icon: Int? = null) {
    Surface(color = rgb(fill), contentColor = rgb(ink), shape = RoundedCornerShape(8.dp)) {
        Row(Modifier.padding(horizontal = 8.dp, vertical = 2.dp), Arrangement.spacedBy(6.dp), Alignment.CenterVertically) {
            if (icon != null) LineIcon(icon, Modifier.size(13.dp))
            Text(text, style = MaterialTheme.typography.labelMedium)
        }
    }
}

@Composable
fun SuccessChip(text: String) = Chip(text, InkGold.SUCCESS, InkGold.SUCCESS_BG, R.drawable.ic_check)
