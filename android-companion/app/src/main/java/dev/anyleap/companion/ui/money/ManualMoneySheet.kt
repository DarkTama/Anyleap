package dev.anyleap.companion.ui.money

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.DatePicker
import androidx.compose.material3.DatePickerDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.SuggestionChip
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TimeInput
import androidx.compose.material3.rememberDatePickerState
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.rememberTimePickerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.error
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import dev.anyleap.companion.ui.Muted
import dev.anyleap.companion.ui.theme.InkGold
import dev.anyleap.companion.ui.theme.rgb
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale
import kotlinx.coroutines.launch
import uniffi.anyleap_proto.MoneyRow
import uniffi.anyleap_proto.TransactionRetention
import uniffi.anyleap_proto.TxClassification

private val DATE = DateTimeFormatter.ofPattern("d MMM yyyy", Locale.ENGLISH)
private val TIME = DateTimeFormatter.ofPattern("HH:mm", Locale.ENGLISH)

/**
 * Add, edit or delete one row by hand (SPEC-41). What is typed lives in the caller's saved state:
 * this only shows [draft] and reports changes. [dirty] makes leaving ask once.
 * [row] is the stored row being edited, for the choices of how it is counted.
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun ManualMoneySheet(
    draft: ManualDraft,
    dirty: Boolean,
    tried: Boolean,
    problem: String?,
    retention: TransactionRetention?,
    categories: List<String>,
    row: MoneyRow?,
    pcCount: Int,
    onChange: (ManualDraft) -> Unit,
    onSave: () -> Unit,
    onDelete: () -> Unit,
    onChoose: (TxClassification?) -> Unit,
    onClose: () -> Unit,
) {
    var asking by rememberSaveable { mutableStateOf(false) }
    var pickDate by rememberSaveable { mutableStateOf(false) }
    var pickTime by rememberSaveable { mutableStateOf(false) }
    val sheet = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val scope = rememberCoroutineScope()
    val leave = { if (dirty) asking = true else onClose() }
    val keep = {
        asking = false
        scope.launch { sheet.show() }
        Unit
    }
    val errors = if (tried) draftErrors(draft, retention, System.currentTimeMillis()) else emptyMap()
    val zone = ZoneId.systemDefault()
    val at = Instant.ofEpochMilli(draft.timestampMs).atZone(zone)

    // No swipe to dismiss: a scroll that runs past the top must not throw typed values away.
    ModalBottomSheet(leave, sheetState = sheet, sheetGesturesEnabled = false, dragHandle = null) {
        Column(
            Modifier.imePadding().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp).padding(top = 20.dp, bottom = 24.dp),
            Arrangement.spacedBy(8.dp),
        ) {
            Text(
                if (draft.isNew) "Add transaction" else "Edit transaction",
                style = MaterialTheme.typography.titleMedium, color = rgb(InkGold.TEXT_STRONG),
                modifier = Modifier.semantics { heading() },
            )
            Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp)) {
                listOf("Out" to true, "In" to false).forEach { (label, out) ->
                    FilterChip(
                        draft.out == out, { onChange(draft.copy(out = out)) }, { Text(label) },
                        Modifier.weight(1f).heightIn(min = 48.dp),
                    )
                }
            }
            AmountInput(draft.amount, { onChange(draft.copy(amount = it)) }, errors[DraftField.Amount])
            Field(
                draft.currency, { onChange(draft.copy(currency = it.uppercase(Locale.ROOT).take(3))) }, "Currency",
                errors[DraftField.Currency], KeyboardOptions(capitalization = KeyboardCapitalization.Characters),
            )
            Field(
                draft.category, { onChange(draft.copy(category = it)) }, "Category", errors[DraftField.Category],
                KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
            )
            if (categories.isNotEmpty()) {
                Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), Arrangement.spacedBy(8.dp)) {
                    categories.forEach { c ->
                        SuggestionChip(
                            { onChange(draft.copy(category = c)) }, { Text(c) },
                            Modifier.heightIn(min = 48.dp).semantics { contentDescription = "Use category $c" },
                        )
                    }
                }
            }
            Field(
                draft.note, { onChange(draft.copy(note = it)) }, "Note (optional)", errors[DraftField.Note],
                KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
            )
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                val date = DATE.format(at)
                val time = TIME.format(at)
                OutlinedButton({ pickDate = true }, Modifier.heightIn(min = 48.dp).semantics { contentDescription = "Date, $date" }) { Text(date) }
                OutlinedButton({ pickTime = true }, Modifier.heightIn(min = 48.dp).semantics { contentDescription = "Time, $time" }) { Text(time) }
            }
            errors[DraftField.Time]?.let { Problem(it) }
            problem?.let { Problem(it) }
            FlowRow(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp, Alignment.End)) {
                TextButton(leave, Modifier.heightIn(min = 48.dp)) { Text("Cancel") }
                if (!draft.isNew) {
                    TextButton(onDelete, Modifier.heightIn(min = 48.dp)) { Text("Delete", color = rgb(InkGold.DANGER)) }
                }
                Button(onSave, Modifier.heightIn(min = 48.dp)) { Text(if (draft.isNew) "Add" else "Save") }
            }
            if (row != null) {
                Column(Modifier.semantics { contentDescription = "How this is counted" }) {
                    classChoices(row).forEach { c ->
                        Row(
                            Modifier.fillMaxWidth().heightIn(min = 48.dp).selectable(c.selected, role = Role.RadioButton) { onChoose(c.value) },
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            RadioButton(c.selected, onClick = null)
                            Text(c.label, Modifier.padding(start = 12.dp), color = rgb(InkGold.TEXT_STRONG))
                        }
                    }
                }
            }
            choiceNote(pcCount)?.takeIf { row != null }?.let { Muted(it) }
        }
    }

    if (asking) {
        AlertDialog(
            onDismissRequest = keep,
            title = { Text(if (draft.isNew) "Discard this transaction?" else "Discard your changes?") },
            confirmButton = { TextButton({ asking = false; onClose() }) { Text("Discard") } },
            dismissButton = { TextButton(keep) { Text("Keep editing") } },
        )
    }
    if (pickDate) {
        val state = rememberDatePickerState(initialSelectedDateMillis = pickerDay(draft.timestampMs, zone))
        DatePickerDialog(
            onDismissRequest = { pickDate = false },
            confirmButton = {
                TextButton({
                    state.selectedDateMillis?.let { onChange(draft.copy(timestampMs = withDay(draft.timestampMs, it, zone))) }
                    pickDate = false
                }) { Text("OK") }
            },
            dismissButton = { TextButton({ pickDate = false }) { Text("Cancel") } },
        ) {
            // At a large font size the calendar is taller than the dialog.
            DatePicker(state, Modifier.verticalScroll(rememberScrollState()))
        }
    }
    if (pickTime) {
        val state = rememberTimePickerState(at.hour, at.minute, is24Hour = true)
        AlertDialog(
            onDismissRequest = { pickTime = false },
            title = { Text("Time") },
            // Typed, not a dial: it fits at any font size.
            text = { TimeInput(state) },
            confirmButton = {
                TextButton({
                    onChange(draft.copy(timestampMs = withTime(draft.timestampMs, state.hour, state.minute, zone)))
                    pickTime = false
                }) { Text("OK") }
            },
            dismissButton = { TextButton({ pickTime = false }) { Text("Cancel") } },
        )
    }
}

@Composable
private fun Field(value: String, onChange: (String) -> Unit, label: String, error: String?, keyboard: KeyboardOptions) {
    OutlinedTextField(
        value, onChange,
        Modifier.fillMaxWidth().semantics { if (error != null) error(error) },
        label = { Text(label) },
        supportingText = error?.let { { Text(it) } },
        isError = error != null,
        keyboardOptions = keyboard,
        singleLine = true,
    )
}

/** [Field] for the amount: it groups while it is typed in, so it has to place the cursor itself. */
@Composable
private fun AmountInput(text: String, onChange: (String) -> Unit, error: String?) {
    var held by remember { mutableStateOf(TextFieldValue(text, TextRange(text.length))) }
    var focused by remember { mutableStateOf(false) }
    val shown = if (held.text == text) held else TextFieldValue(text, TextRange(text.length))
    OutlinedTextField(
        shown,
        { typed ->
            held = if (typed.text == shown.text) {
                typed
            } else {
                // The Delete key leaves the cursor where it was.
                val forward = shown.selection.collapsed && typed.selection.end == shown.selection.end
                val next = groupAmount(shown.text, typed.text, typed.selection.end, forward)
                if (next.text == typed.text && next.cursor == typed.selection.end) typed
                else TextFieldValue(next.text, TextRange(next.cursor))
            }
            if (held.text != text) onChange(held.text)
        },
        Modifier.fillMaxWidth().onFocusChanged {
            if (focused && !it.isFocused) tidyAmount(text).let { tidy -> if (tidy != text) onChange(tidy) }
            focused = it.isFocused
        }.semantics { if (error != null) error(error) },
        label = { Text("Amount") },
        supportingText = error?.let { { Text(it) } },
        isError = error != null,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
        singleLine = true,
    )
}

@Composable
private fun Problem(text: String) {
    Text(
        text, color = rgb(InkGold.DANGER), style = MaterialTheme.typography.bodyMedium,
        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
    )
}
