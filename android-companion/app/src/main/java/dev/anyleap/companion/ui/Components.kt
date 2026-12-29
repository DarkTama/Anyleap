package dev.anyleap.companion.ui

import androidx.annotation.DrawableRes
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Switch
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import dev.anyleap.companion.data.Choices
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

/** A switch with its title and what it does; the whole row toggles. */
@Composable
fun SwitchRow(title: String, note: String, checked: Boolean, description: String, onChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).toggleable(checked, role = Role.Switch, onValueChange = onChange)
            .semantics { contentDescription = description },
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.titleSmall)
            Muted(note)
        }
        Switch(checked, onCheckedChange = null)
    }
}

/** What one PC is sent: on the question after pairing and on the PC's page. [below] adds to a row. */
@Composable
fun SharingSwitches(
    pcName: String,
    choices: Choices,
    /** One switch's change, applied to what is stored then: two quick taps must not undo each other. */
    onChange: ((Choices) -> Choices) -> Unit,
    belowMoney: @Composable () -> Unit = {},
    belowPhotos: @Composable () -> Unit = {},
) {
    SwitchRow("Notifications", "Also what Messages come from.", choices.notifications, "Send notifications to $pcName") {
        on -> onChange { it.copy(notifications = on) }
    }
    SwitchRow("Money", "Transactions from your Money apps.", choices.money, "Send Money to $pcName") {
        on -> onChange { it.copy(money = on) }
    }
    belowMoney()
    SwitchRow("Photos", "What you allow under Photos PCs may see.", choices.photos, "Send photos to $pcName") {
        on -> onChange { it.copy(photos = on) }
    }
    belowPhotos()
}

@Composable
fun ManageSwitch(pcName: String, on: Boolean, onChange: (Boolean) -> Unit) =
    SwitchRow("May manage settings", "Lets this PC change AnyLeap settings on this phone.", on, "$pcName may manage settings", onChange)

@Composable
fun PlaySoundSwitch(pcName: String, on: Boolean, onChange: (Boolean) -> Unit) =
    SwitchRow("May play sound here", "Lets this PC play its sound on this phone.", on, "$pcName may play sound here", onChange)

/** Only in a build with the phone helper. */
@Composable
fun ControlSwitch(pcName: String, on: Boolean, onChange: (Boolean) -> Unit) = SwitchRow(
    "May control this phone",
    "Lets this PC see and use the screen through the phone helper without asking here each time. A notification shows it and has Stop.",
    on, "$pcName may control this phone", onChange,
)

/** Only in a build with the phone helper (SPEC-50). */
@Composable
fun HearSoundSwitch(pcName: String, on: Boolean, onChange: (Boolean) -> Unit) = SwitchRow(
    "May send this phone's sound to this PC",
    "Lets this PC play this phone's sound on it without asking here each time. A notification shows it and has Stop.",
    on, "$pcName may receive this phone's sound", onChange,
)

/** Any build (SPEC-51). */
@Composable
fun MicSwitch(pcName: String, on: Boolean, onChange: (Boolean) -> Unit) = SwitchRow(
    "May use this phone's microphone",
    "Lets this PC use this phone's microphone. Android may still ask for a tap when the microphone starts. A notification shows it and has Stop.",
    on, "$pcName may use this phone's microphone", onChange,
)

/** A card that opens another page. */
@Composable
fun NavRow(title: String, summary: String, onOpen: () -> Unit, ink: Color = MaterialTheme.colorScheme.onSurfaceVariant) {
    InkCard(Modifier.clip(RoundedCornerShape(16.dp)).clickable(role = Role.Button, onClick = onOpen)) {
        Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(title, style = MaterialTheme.typography.titleSmall)
                Text(summary, color = ink, style = MaterialTheme.typography.bodySmall)
            }
            // The back arrow turned round: it points into the page.
            LineIcon(R.drawable.ic_back, Modifier.rotate(180f))
        }
    }
}

@Composable
fun RadioRow(label: String, selected: Boolean, onSelect: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).selectable(selected, role = Role.RadioButton, onClick = onSelect),
        Arrangement.spacedBy(8.dp),
        Alignment.CenterVertically,
    ) {
        RadioButton(selected, onClick = null)
        Text(label, style = MaterialTheme.typography.bodyLarge)
    }
}
