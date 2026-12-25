package dev.anyleap.companion.ui.money

import android.app.Activity
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.anyleap.companion.R
import dev.anyleap.companion.data.MoneyPrefs
import dev.anyleap.companion.platform.MoneyHub
import dev.anyleap.companion.platform.launcherApps
import dev.anyleap.companion.ui.InkCard
import dev.anyleap.companion.ui.LineIcon
import dev.anyleap.companion.ui.Muted
import dev.anyleap.companion.ui.theme.InkGold
import dev.anyleap.companion.ui.theme.rgb
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.anyleap_proto.ActionResult
import uniffi.anyleap_proto.MoneySourceConfig
import uniffi.anyleap_proto.MoneySourceType
import uniffi.anyleap_proto.TransactionRetention

/** Which part of "add an app" is on screen. */
private sealed interface Adding {
    data object Picking : Adding
    data class Types(val pkg: String, val label: String) : Adding
}

/** The apps Money reads, how long transactions are kept, the matching window, the limits and the lock. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MoneySourcesScreen(
    hub: MoneyHub,
    prefs: MoneyPrefs,
    session: LockSession,
    pcCount: Int,
    lockBroken: Boolean,
    onBack: () -> Unit,
) {
    val context = LocalContext.current
    val config by hub.config.collectAsStateWithLifecycle()
    val lockOn by prefs.lockOn.collectAsStateWithLifecycle()
    var adding by remember { mutableStateOf<Adding?>(null) }
    BackHandler { if (adding is Adding.Types) adding = Adding.Picking else if (adding != null) adding = null else onBack() }
    val scope = rememberCoroutineScope()
    val snackbar = remember { SnackbarHostState() }
    var removing by remember { mutableStateOf<Pair<String, MoneySourceConfig>?>(null) }
    var renaming by remember { mutableStateOf<Pair<String, MoneySourceConfig>?>(null) }
    var confirmShorter by remember { mutableStateOf<TransactionRetention?>(null) }
    // The name the user knows an app by: read off the main thread, from the launcher list.
    val labels by produceState(emptyMap<String, String>()) {
        value = withContext(Dispatchers.IO) { launcherApps(context).toMap() }
    }
    LaunchedEffect(Unit) { hub.retryOpen() }

    suspend fun saved(result: ActionResult) {
        if (result != ActionResult.OK) snackbar.showSnackbar("Your change could not be saved. It is kept for now.")
    }

    val cfg = config
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(if (adding != null) "Add a Money source" else "Money sources") },
                navigationIcon = {
                    IconButton(
                        { if (adding is Adding.Types) adding = Adding.Picking else if (adding != null) adding = null else onBack() },
                        Modifier.semantics { contentDescription = "Back" },
                    ) { LineIcon(R.drawable.ic_back) }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        val modifier = Modifier.fillMaxSize().consumeWindowInsets(padding).imePadding().padding(horizontal = 16.dp)
        when (val step = adding) {
            Adding.Picking -> PickApp(
                labels, modifier, padding,
                installed = { (cfg?.apps.orEmpty().map { it.`package` }.toSet()) },
                onPick = { pkg, label -> adding = Adding.Types(pkg, label) },
            )
            is Adding.Types -> PickTypes(step.label, modifier, padding) { types, name ->
                val had = cfg?.apps?.firstOrNull { it.`package` == step.pkg }?.sources.orEmpty()
                adding = null
                scope.launch { saved(hub.setSourcesHere(step.pkg, addSources(had, step.label, types, name))) }
            }
            null -> LazyColumn(modifier, contentPadding = padding, verticalArrangement = Arrangement.spacedBy(10.dp)) {
                if (lockBroken) item(key = "lockbroken") {
                    InkCard {
                        Text(LOCK_BROKEN_TEXT, color = rgb(InkGold.WARNING))
                        OutlinedButton({ prefs.setLock(false) }, Modifier.heightIn(min = 48.dp)) { Text("Turn off the lock") }
                    }
                }
                item(key = "intro") {
                    Muted("Only these apps are read for Money. Notifications that are not transactions are never saved.")
                }
                if (cfg == null) item(key = "wait") { Muted("Money is not open yet.") }
                else {
                    if (cfg.apps.isEmpty()) item(key = "none") {
                        InkCard { Text("No Money sources yet.", color = rgb(InkGold.TEXT_STRONG)) }
                    }
                    items(cfg.apps, key = { it.`package` }) { app ->
                        InkCard {
                            Text(
                                labels[app.`package`] ?: app.`package`, style = MaterialTheme.typography.titleSmall,
                                color = rgb(InkGold.TEXT_STRONG), modifier = Modifier.semantics { heading() },
                            )
                            app.sources.forEach { src ->
                                SourceRow(
                                    src,
                                    onSwitch = { on -> scope.launch { saved(hub.setSourcesHere(app.`package`, switchSource(app.sources, src.id, on))) } },
                                    onRename = { renaming = app.`package` to src },
                                    onRemove = { removing = app.`package` to src },
                                )
                            }
                        }
                    }
                    item(key = "add") {
                        Button({ adding = Adding.Picking }, Modifier.fillMaxWidth().heightIn(min = 48.dp)) { Text("Add an app") }
                    }
                    item(key = "keep") { RetentionCard(cfg.retention) { next ->
                        if (shortens(cfg.retention, next)) confirmShorter = next
                        else scope.launch { saved(hub.updateConfig { it.copy(retention = next) }) }
                    } }
                    item(key = "window") {
                        WindowCard(cfg.transferWindowMinutes.toInt()) { minutes ->
                            scope.launch { saved(hub.updateConfig { it.copy(transferWindowMinutes = minutes.toUInt()) }) }
                        }
                    }
                    item(key = "limits") {
                        LimitsCard(cfg, hub) { scope.launch { saved(it) } }
                    }
                }
                item(key = "lock") {
                    LockCard(lockOn, lockBroken, session, prefs, pcCount)
                }
            }
        }
    }

    removing?.let { (pkg, src) ->
        AlertDialog(
            onDismissRequest = { removing = null },
            title = { Text("Remove ${src.label ?: kindOf(src.sourceType).label}?") },
            text = { Text(REMOVE_SOURCE_NOTE) },
            dismissButton = { TextButton({ removing = null }) { Text("Cancel") } },
            confirmButton = {
                TextButton({
                    removing = null
                    val had = config?.apps?.firstOrNull { it.`package` == pkg }?.sources.orEmpty()
                    scope.launch { saved(hub.setSourcesHere(pkg, removeSource(had, src.id))) }
                }) { Text("Remove") }
            },
        )
    }
    renaming?.let { (pkg, src) ->
        var text by remember(src.id) { mutableStateOf(src.label.orEmpty()) }
        AlertDialog(
            onDismissRequest = { renaming = null },
            title = { Text("Name this source") },
            text = {
                OutlinedTextField(text, { text = it }, singleLine = true, label = { Text("Name (optional)") })
            },
            dismissButton = { TextButton({ renaming = null }) { Text("Cancel") } },
            confirmButton = {
                TextButton({
                    renaming = null
                    val had = config?.apps?.firstOrNull { it.`package` == pkg }?.sources.orEmpty()
                    scope.launch { saved(hub.setSourcesHere(pkg, renameSource(had, src.id, text))) }
                }) { Text("Save") }
            },
        )
    }
    confirmShorter?.let { next ->
        AlertDialog(
            onDismissRequest = { confirmShorter = null },
            title = { Text("Keep transactions for ${retentionLabel(next)}?") },
            text = { Text(shortenText(next)) },
            dismissButton = { TextButton({ confirmShorter = null }) { Text("Cancel") } },
            confirmButton = {
                TextButton({
                    confirmShorter = null
                    scope.launch { saved(hub.updateConfig { it.copy(retention = next) }) }
                }) { Text("Delete older ones") }
            },
        )
    }
}

@Composable
private fun SourceRow(src: MoneySourceConfig, onSwitch: (Boolean) -> Unit, onRename: () -> Unit, onRemove: () -> Unit) {
    val name = src.label ?: kindOf(src.sourceType).label
    var menu by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth().heightIn(min = 56.dp), Arrangement.spacedBy(4.dp), Alignment.CenterVertically) {
        Column(
            Modifier.weight(1f).toggleable(src.enabled, role = Role.Switch, onValueChange = onSwitch)
                .semantics { contentDescription = "$name, ${kindOf(src.sourceType).label}, ${if (src.enabled) "on" else "off"}" },
        ) {
            Text(name, color = rgb(InkGold.TEXT_STRONG))
            Muted(kindOf(src.sourceType).label + if (src.enabled) "" else " · Off")
        }
        Switch(src.enabled, onCheckedChange = null)
        Box {
            IconButton({ menu = true }, Modifier.semantics { contentDescription = "More options for $name" }) { LineIcon(R.drawable.ic_more) }
            DropdownMenu(menu, { menu = false }) {
                DropdownMenuItem(text = { Text("Rename") }, onClick = { menu = false; onRename() })
                DropdownMenuItem(text = { Text("Remove") }, onClick = { menu = false; onRemove() })
            }
        }
    }
}

@Composable
private fun PickApp(
    labels: Map<String, String>,
    modifier: Modifier,
    padding: androidx.compose.foundation.layout.PaddingValues,
    installed: () -> Set<String>,
    onPick: (String, String) -> Unit,
) {
    var query by rememberSaveable { mutableStateOf("") }
    val context = LocalContext.current
    val apps = remember(labels, query) {
        labels.entries.filter { it.key != context.packageName && query.trim().lowercase() in it.value.lowercase() }
            .sortedBy { it.value.lowercase() }
    }
    LazyColumn(modifier, contentPadding = padding, verticalArrangement = Arrangement.spacedBy(4.dp)) {
        item(key = "search") {
            OutlinedTextField(query, { query = it }, Modifier.fillMaxWidth(), singleLine = true, label = { Text("Search apps") })
        }
        if (apps.isEmpty()) item(key = "none") { Muted("No app matches.") }
        items(apps, key = { it.key }) { (pkg, label) ->
            Column(Modifier.fillMaxWidth().heightIn(min = 56.dp).clickable(role = Role.Button) { onPick(pkg, label) }, Arrangement.Center) {
                Text(label, color = rgb(InkGold.TEXT_STRONG))
                if (pkg in installed()) Muted("Already has a source")
            }
            HorizontalDivider(color = rgb(InkGold.INK_700))
        }
    }
}

@Composable
private fun PickTypes(
    appLabel: String,
    modifier: Modifier,
    padding: androidx.compose.foundation.layout.PaddingValues,
    onSave: (List<MoneySourceType>, String?) -> Unit,
) {
    var picked by rememberSaveable { mutableStateOf(setOf<Int>()) }
    var name by rememberSaveable { mutableStateOf("") }
    LazyColumn(modifier, contentPadding = padding, verticalArrangement = Arrangement.spacedBy(6.dp)) {
        item(key = "t") { Text("What does $appLabel send?", style = MaterialTheme.typography.titleSmall, color = rgb(InkGold.TEXT_STRONG)) }
        item(key = "types") {
            Column {
                SOURCE_KINDS.forEachIndexed { i, kind ->
                    val on = i in picked
                    Row(
                        Modifier.fillMaxWidth().heightIn(min = 48.dp)
                            .toggleable(on, role = Role.Checkbox) { picked = if (it) picked + i else picked - i },
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Checkbox(on, onCheckedChange = null)
                        Column(Modifier.padding(start = 12.dp)) {
                            Text(kind.label, color = rgb(InkGold.TEXT_STRONG))
                            Muted(kind.templateLabel)
                        }
                    }
                }
            }
        }
        item(key = "hint") { Muted("Many wallets also offer paylater. Tick both if you use both.") }
        item(key = "name") {
            OutlinedTextField(name, { name = it }, Modifier.fillMaxWidth(), singleLine = true, label = { Text("Name (optional)") })
        }
        item(key = "save") {
            Button(
                { onSave(picked.sorted().map { SOURCE_KINDS[it].type }, name) },
                Modifier.fillMaxWidth().heightIn(min = 48.dp), enabled = picked.isNotEmpty(),
            ) { Text("Save source") }
        }
    }
}

@Composable
private fun RetentionCard(current: TransactionRetention, onPick: (TransactionRetention) -> Unit) {
    InkCard {
        Text("Keep transactions for", color = rgb(InkGold.TEXT_STRONG), style = MaterialTheme.typography.titleSmall)
        Muted("Older ones are deleted from this phone.")
        Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp)) {
            RETENTIONS.forEach { (value, label) ->
                FilterChip(value == current, { onPick(value) }, { Text(label) }, Modifier.weight(1f).heightIn(min = 48.dp))
            }
        }
    }
}

@Composable
private fun WindowCard(current: Int, onSave: (Int) -> Unit) {
    var text by rememberSaveable(current) { mutableStateOf(current.toString()) }
    val parsed = parseWindow(text)
    InkCard {
        Text("Match transfers within", color = rgb(InkGold.TEXT_STRONG), style = MaterialTheme.typography.titleSmall)
        Muted("A payment out and a payment in this close, for the same amount, count as one transfer between your accounts.")
        OutlinedTextField(
            text, { text = it.filter(Char::isDigit).take(3) }, Modifier.fillMaxWidth(), singleLine = true,
            label = { Text("Minutes (1 to 60)") }, isError = parsed == null,
            supportingText = { if (parsed == null) Text("Enter a number from 1 to 60.") },
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
        )
        OutlinedButton({ parsed?.let(onSave) }, Modifier.heightIn(min = 48.dp), enabled = parsed != null && parsed != current) { Text("Save") }
    }
}

@Composable
private fun LimitsCard(cfg: uniffi.anyleap_proto.MoneyConfigWire, hub: MoneyHub, report: (ActionResult) -> Unit) {
    val scope = rememberCoroutineScope()
    val currencies by produceState(emptyList<String>(), cfg.revision) {
        value = withContext(Dispatchers.IO) { hub.summary(uniffi.anyleap_proto.MoneyPeriod.MONTH, null, System.currentTimeMillis(), 0)?.currencies.orEmpty() }
    }
    val shown = limitCurrencies(currencies, cfg.largeIncome)
    InkCard {
        Text("Large income", color = rgb(InkGold.TEXT_STRONG), style = MaterialTheme.typography.titleSmall)
        Muted("Income at or above the limit is marked. Leave empty to turn it off. One limit per currency.")
        if (shown.isEmpty()) Muted("A currency appears here once Money has seen a transaction in it.")
        shown.forEach { code ->
            val current = cfg.largeIncome.firstOrNull { it.currency == code }?.minor
            var text by rememberSaveable(code, current) { mutableStateOf(current?.let(::limitText).orEmpty()) }
            val off = text.isBlank() || text.trim() == "0"
            val parsed = if (off) null else limitFromText(text)
            val valid = off || parsed != null
            OutlinedTextField(
                text, { text = it }, Modifier.fillMaxWidth(), singleLine = true,
                label = { Text("Limit in $code") }, isError = !valid,
                supportingText = { if (!valid) Text("Enter an amount, like 5000000.") else limitHint(text, code)?.let { Text(it) } },
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
            )
            OutlinedButton(
                { scope.launch { report(hub.updateConfig { it.copy(largeIncome = withLimit(it.largeIncome, code, parsed)) }) } },
                Modifier.heightIn(min = 48.dp), enabled = valid && parsed != current,
            ) { Text("Save limit for $code") }
        }
    }
}

@Composable
private fun LockCard(lockOn: Boolean, broken: Boolean, session: LockSession, prefs: MoneyPrefs, pcCount: Int) {
    val context = LocalContext.current
    // The user may set or remove the screen lock in system settings and come back: ask again on every resume.
    var secure by remember { mutableStateOf(MoneyLock.deviceSecure(context)) }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { secure = MoneyLock.deviceSecure(context) }
    val hint = lockSwitchHint(secure)
    var failed by remember { mutableStateOf(false) }
    val activity = context as? Activity
    val enabled = if (lockOn) true else canTurnOn(secure)
    InkCard {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 56.dp).toggleable(lockOn, enabled = enabled, role = Role.Switch) { want ->
                failed = false
                if (want || mustAskToTurnOff(secure)) {
                    if (activity == null) return@toggleable
                    MoneyLock.ask(activity, session, if (want) "Turn on the Money lock" else "Turn off the Money lock") { ok ->
                        if (ok) prefs.setLock(want) else failed = true
                    }
                } else {
                    prefs.setLock(want)
                }
            }.semantics { contentDescription = "Lock Money, ${if (lockOn) "on" else "off"}" },
            Arrangement.spacedBy(12.dp), Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f)) {
                Text("Lock Money", color = rgb(InkGold.TEXT_STRONG), style = MaterialTheme.typography.titleSmall)
                Muted("Ask for your fingerprint or screen lock to open Money. Capture and sync go on while it is locked.")
            }
            Switch(lockOn, onCheckedChange = null, enabled = enabled)
        }
        if (hint != null && !lockOn) Text(hint, color = rgb(InkGold.WARNING), style = MaterialTheme.typography.bodySmall)
        if (failed) Text("The lock was not changed.", color = rgb(InkGold.WARNING), style = MaterialTheme.typography.bodySmall)
        if (pcCount > 0) Muted("Only this phone can change this. A PC cannot.")
    }
}
