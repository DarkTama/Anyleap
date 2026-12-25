package dev.anyleap.companion.ui.pair

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import dev.anyleap.companion.data.Choices
import dev.anyleap.companion.ui.InkCard
import dev.anyleap.companion.ui.ManageSwitch
import dev.anyleap.companion.ui.Muted
import dev.anyleap.companion.ui.SharingSwitches

/**
 * The question after pairing. None of the three is sent until "Save"; leaving keeps everything off.
 * The switches survive rotation and a killed process, for this [pcId] only.
 */
@Composable
fun PairedScreen(pcId: String, name: String, preset: Choices, onSave: (Choices, mayManage: Boolean) -> Unit) {
    var notifications by rememberSaveable(pcId) { mutableStateOf(preset.notifications) }
    var money by rememberSaveable(pcId) { mutableStateOf(preset.money) }
    var photos by rememberSaveable(pcId) { mutableStateOf(preset.photos) }
    // Never pre-set, whatever it was before.
    var mayManage by rememberSaveable(pcId) { mutableStateOf(false) }
    Scaffold { padding ->
        Column(
            Modifier.fillMaxSize().padding(padding).verticalScroll(rememberScrollState()).padding(16.dp),
            Arrangement.spacedBy(12.dp),
        ) {
            Text("What may $name receive?", style = MaterialTheme.typography.titleLarge)
            Muted("None of these is sent until you save. You can change this later on the PC's page.")
            InkCard {
                SharingSwitches(
                    name,
                    Choices(notifications, money, photos),
                    onChange = { change ->
                        val next = change(Choices(notifications, money, photos))
                        notifications = next.notifications
                        money = next.money
                        photos = next.photos
                    },
                )
            }
            InkCard { ManageSwitch(name, mayManage) { mayManage = it } }
            Button(
                { onSave(Choices(notifications, money, photos), mayManage) },
                Modifier.fillMaxWidth().heightIn(min = 48.dp),
            ) { Text("Save") }
        }
    }
}
