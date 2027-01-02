package dev.anyleap.companion.ui.money

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.anyleap.companion.R
import dev.anyleap.companion.data.MoneyPrefs
import dev.anyleap.companion.data.MoneyState
import dev.anyleap.companion.data.MoneyStore
import dev.anyleap.companion.platform.AccessGrants
import dev.anyleap.companion.platform.HandResult
import dev.anyleap.companion.platform.MoneyHub
import dev.anyleap.companion.ui.InkCard
import dev.anyleap.companion.ui.LineIcon
import dev.anyleap.companion.ui.Muted
import dev.anyleap.companion.ui.onboarding.Access
import dev.anyleap.companion.ui.theme.InkGold
import dev.anyleap.companion.ui.theme.rgb
import java.util.TimeZone
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.anyleap_proto.ActionResult
import uniffi.anyleap_proto.MoneyDirectionFilter
import uniffi.anyleap_proto.MoneyOp
import uniffi.anyleap_proto.MoneyPeriod
import uniffi.anyleap_proto.MoneyRow
import uniffi.anyleap_proto.MoneyRowKind
import uniffi.anyleap_proto.MoneySummary
import uniffi.anyleap_proto.TxClassification
import uniffi.anyleap_proto.newManualId

private class MoneyData(val summary: MoneySummary, val rows: List<MoneyRow>, val more: Boolean)

/** The Money dashboard. Reads come from the hub off the main thread; it reads again when the book changes. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MoneyScreen(
    hub: MoneyHub,
    store: MoneyStore,
    prefs: MoneyPrefs,
    pcCount: Int,
    lockBroken: Boolean,
    onTurnOffLock: () -> Unit,
    onSources: () -> Unit,
    onBack: () -> Unit,
) {
    BackHandler(onBack = onBack)
    val context = LocalContext.current
    val state by store.state.collectAsStateWithLifecycle()
    val changes by hub.changes.collectAsStateWithLifecycle()
    val config by hub.config.collectAsStateWithLifecycle()
    val unsaved by hub.unsaved.collectAsStateWithLifecycle()
    val dismissed by prefs.dismissedSetAside.collectAsStateWithLifecycle()
    var access by remember { mutableStateOf(AccessGrants.current(context).contains(Access.NotificationAccess)) }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { access = AccessGrants.current(context).contains(Access.NotificationAccess) }
    // Opens the book if it is not open; a button on an unavailable book is not dead.
    LaunchedEffect(Unit) { hub.retryOpen() }

    var periodIx by rememberSaveable { mutableIntStateOf(1) }
    var directionIx by rememberSaveable { mutableIntStateOf(0) }
    var currency by rememberSaveable { mutableStateOf<String?>(null) }
    var source by rememberSaveable { mutableStateOf<String?>(null) }
    var shown by rememberSaveable { mutableIntStateOf(PAGE) }
    var openId by rememberSaveable { mutableStateOf<String?>(null) }
    var data by remember { mutableStateOf<MoneyData?>(null) }
    // What is typed, and what the sheet opened with. Saved: it outlives a rotation, the lock and the process.
    var typed by rememberSaveable { mutableStateOf<List<String>?>(null) }
    var opened by rememberSaveable { mutableStateOf<List<String>?>(null) }
    var tried by rememberSaveable { mutableStateOf(false) }
    var problem by rememberSaveable { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var categories by remember { mutableStateOf(emptyList<String>()) }
    var handRows by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val snackbar = remember { SnackbarHostState() }
    val query = MoneyQuery(PERIODS[periodIx].value, currency, DIRECTION_FILTERS[directionIx].value, source)

    LaunchedEffect(periodIx, directionIx, currency, source, shown, changes, state) {
        if (state !is MoneyState.Ready) return@LaunchedEffect
        val now = System.currentTimeMillis()
        val offset = TimeZone.getDefault().getOffset(now) / 60_000
        val summary = hub.summary(query.period, query.currency, now, offset) ?: return@LaunchedEffect
        val rows = hub.rows(query.copy(currency = summary.currency).filter(now, offset), 0u, rowsToAsk(shown)) ?: return@LaunchedEffect
        categories = hub.categories()
        data = MoneyData(summary, rows.take(shown), hasMore(rows.size, shown))
        handRows = hub.rows(MoneyQuery(query.period, source = MANUAL_SOURCE).filter(now, offset), 0u, 1u)?.isNotEmpty() == true
    }

    fun openSheet(draft: ManualDraft) {
        typed = draft.toList()
        opened = draft.toList()
        tried = false
        problem = null
    }
    fun closeSheet() {
        typed = null
        opened = null
    }

    val sources = config?.apps?.sumOf { it.sources.size } ?: 0
    // Not "empty" before the first read is back.
    val view = if (state is MoneyState.Ready && data == null) MoneyView.Loading
    // The summary names no currency when every row is left out; they must stay in reach.
    else moneyView(state, access, sources, data?.summary?.currencies?.isNotEmpty() == true || categories.isNotEmpty())
    // Listing the folder is disk work: off the main thread.
    val names by produceState(emptyList<String>(), state, changes) { value = withContext(Dispatchers.IO) { store.setAsideNames() } }
    val unseen = unseenSetAside(names, dismissed)

    // At a very large font the bar has no room for two buttons beside the title.
    val largeText = LocalDensity.current.fontScale >= 1.5f
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Money") },
                actions = {
                    if (!largeText) TextButton(onSources) { Text("Money sources") }
                    // Also without a source: a row by hand needs none.
                    if (state is MoneyState.Ready) {
                        Button(
                            { openSheet(newDraft(newManualId(), data?.summary?.currency, System.currentTimeMillis())) },
                            Modifier.padding(start = 4.dp, end = 8.dp).heightIn(min = 48.dp)
                                .semantics { contentDescription = "Add transaction" },
                        ) { Text("Add") }
                    }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        LazyColumn(
            modifier = Modifier.fillMaxSize().consumeWindowInsets(padding).imePadding().padding(horizontal = 16.dp),
            contentPadding = padding,
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            if (largeText) item(key = "sources") {
                OutlinedButton(onSources, Modifier.heightIn(min = 48.dp)) { Text("Money sources") }
            }
            if (lockBroken) item(key = "lock") {
                NoticeCard(LOCK_BROKEN_TEXT, "Turn off the lock", onTurnOffLock)
            }
            if (unsaved) item(key = "unsaved") {
                NoticeCard("Your last change could not be saved. It is kept for now.", "Try again", hub::retrySave, live = true)
            }
            if (unseen.isNotEmpty() && view != MoneyView.Loading) item(key = "aside") {
                NoticeCard(SET_ASIDE_TEXT, "Got it", { prefs.dismissSetAside(unseen) })
            }
            if (view == MoneyView.Content && accessBanner(state, access, sources)) item(key = "access") {
                NoticeCard(
                    "Money cannot read notifications now, so new transactions are missed.",
                    "Allow notification access",
                    { AccessGrants.openSettings(context, Access.NotificationAccess) },
                )
            }
            when (view) {
                MoneyView.Loading -> item(key = "loading") {
                    Row(Modifier.fillMaxWidth().padding(24.dp), Arrangement.Center) { CircularProgressIndicator() }
                }
                MoneyView.TooNew -> item(key = "state") {
                    StateCard(
                        "Money was saved by a newer version",
                        "Update AnyLeap on this phone to see it. Nothing was changed.",
                        null, {},
                    )
                }
                MoneyView.Unavailable -> item(key = "state") {
                    StateCard(
                        "Money cannot be opened right now",
                        "Your data is untouched. The phone's secure storage may be busy.",
                        "Try again", hub::retryOpen,
                    )
                }
                MoneyView.NoSources -> item(key = "state") {
                    StateCard(
                        "No Money sources yet",
                        "Choose the banking and wallet apps AnyLeap should read, or tap Add to type a transaction yourself. Only the apps you choose are read, and messages that are not transactions are never saved.",
                        "Add a Money source", onSources,
                    )
                }
                MoneyView.NoAccess -> item(key = "state") {
                    StateCard(
                        "AnyLeap cannot read notifications",
                        "Allow notification access so Money can see transactions from your apps.",
                        "Allow notification access", { AccessGrants.openSettings(context, Access.NotificationAccess) },
                    )
                }
                MoneyView.NoTransactions -> item(key = "state") {
                    StateCard(
                        "Nothing recorded yet",
                        "New transactions from your Money apps show up here as they arrive. Notifications from before are not included. You can also tap Add to type one yourself.",
                        "Money sources", onSources,
                    )
                }
                MoneyView.Content -> {
                    val d = data
                    if (d != null) content(
                        d, config, periodIx, { periodIx = it; shown = PAGE }, directionIx,
                        { directionIx = it; shown = PAGE }, currency, { currency = it; shown = PAGE }, source,
                        { source = it; shown = PAGE }, { shown = nextShown(shown) }, { if (it.byHand) openSheet(editDraft(it)) else openId = it.id },
                        handRows || source == MANUAL_SOURCE,
                        { row -> scope.launch { dismissBill(hub, row, snackbar) } },
                    )
                }
            }
            item(key = "disclaimer") {
                Muted(
                    "Estimate only, from your apps' notifications and what you add by hand.",
                    Modifier.padding(bottom = 16.dp),
                )
            }
        }
    }

    val row = data?.rows?.firstOrNull { it.id == openId && it.kind == MoneyRowKind.TRANSACTION }
    if (row != null) {
        TransactionSheet(
            row, pcCount,
            onDismiss = { openId = null },
            onChoose = { choice ->
                openId = null
                scope.launch { choose(hub, row, choice, snackbar) }
            },
            onNickname = { text ->
                val op = nicknameOp(row, text)
                openId = null
                if (op != null) scope.launch { report(hub.correct(op), snackbar) }
            },
        )
    }

    val draft = remember(typed) { typed?.let(::draftOf) }
    if (draft != null) {
        val stored = data?.rows?.firstOrNull { it.id == draft.id && it.byHand }
        val retention = config?.retention
        ManualMoneySheet(
            draft, dirty = typed != opened, tried, problem, retention, categories,
            row = stored.takeIf { !draft.isNew }, pcCount,
            onChange = { typed = it.toList(); problem = null },
            onSave = {
                tried = true
                val op = putOp(draft)
                if (!busy && op != null && draftErrors(draft, retention, System.currentTimeMillis()).isEmpty()) {
                    busy = true
                    scope.launch {
                        val result = hub.byHand(op)
                        busy = false
                        when {
                            result == HandResult.Saved -> closeSheet()
                            // Kept in memory: the notice on the page says so and offers to try again.
                            result == HandResult.Unsaved -> {
                                closeSheet()
                                snackbar.showSnackbar(handProblem(result))
                            }
                            result == HandResult.Gone && !draft.isNew -> {
                                closeSheet()
                                snackbar.showSnackbar(GONE_TEXT)
                            }
                            else -> problem = handProblem(result)
                        }
                    }
                }
            },
            onDelete = {
                val was = opened?.let(::draftOf)
                if (!busy && was != null) {
                    busy = true
                    scope.launch {
                        // The row as it is now: its values or choice may have changed while the sheet was open.
                        val row = stored?.let(::editDraft) ?: was
                        val result = hub.byHand(MoneyOp.Remove(was.id))
                        busy = false
                        if (result == HandResult.Saved || result == HandResult.Unsaved) {
                            closeSheet()
                            val asked = snackbar.showSnackbar("Deleted.", "Undo", duration = SnackbarDuration.Long)
                            if (asked == SnackbarResult.ActionPerformed) {
                                val back = applyUndo(undoDeleteOps(row, newManualId()), hub::byHand)
                                if (back != HandResult.Saved) snackbar.showSnackbar(handProblem(back))
                            }
                        } else if (result == HandResult.Gone) {
                            closeSheet()
                            snackbar.showSnackbar(GONE_TEXT)
                        } else {
                            problem = handProblem(result)
                        }
                    }
                }
            },
            onChoose = { choice ->
                val row = stored ?: return@ManualMoneySheet
                if (typed == opened) {
                    closeSheet()
                    scope.launch { choose(hub, row, choice, snackbar) }
                } else {
                    // Applied at once; what is typed stays until "Save". The choice is noted on both
                    // drafts, so an undo of a delete knows it when the row has left the list.
                    scope.launch {
                        val result = hub.correct(classifyOp(row, choice))
                        if (result == ActionResult.OK) {
                            typed = typed?.let { draftOf(it).copy(manualClass = choice).toList() }
                            opened = opened?.let { draftOf(it).copy(manualClass = choice).toList() }
                        }
                        report(result, snackbar)
                    }
                }
            },
            onClose = ::closeSheet,
        )
    }
}

private const val GONE_TEXT = "That item is no longer here."

private suspend fun report(result: ActionResult, snackbar: SnackbarHostState) {
    when (result) {
        ActionResult.OK -> Unit
        ActionResult.GONE -> snackbar.showSnackbar(GONE_TEXT)
        else -> snackbar.showSnackbar("Your change could not be saved. It is kept for now.")
    }
}

private suspend fun choose(hub: MoneyHub, row: MoneyRow, choice: TxClassification?, snackbar: SnackbarHostState) {
    val result = hub.correct(classifyOp(row, choice))
    if (result != ActionResult.OK) return report(result, snackbar)
    if (offersUndo(choice)) {
        val asked = snackbar.showSnackbar("Left out of your totals.", "Undo", duration = SnackbarDuration.Long)
        if (asked == SnackbarResult.ActionPerformed) report(hub.correct(undoOp(row)), snackbar)
    }
}

private suspend fun dismissBill(hub: MoneyHub, row: MoneyRow, snackbar: SnackbarHostState) = report(hub.correct(dismissOp(row)), snackbar)

@Composable
private fun NoticeCard(text: String, action: String, onAction: () -> Unit, live: Boolean = false) {
    InkCard(if (live) Modifier.semantics { liveRegion = LiveRegionMode.Polite } else Modifier) {
        Text(text, color = rgb(InkGold.WARNING), style = MaterialTheme.typography.bodyMedium)
        OutlinedButton(onAction, Modifier.heightIn(min = 48.dp)) { Text(action) }
    }
}

@Composable
private fun StateCard(title: String, body: String, action: String?, onAction: () -> Unit) {
    InkCard {
        Text(title, style = MaterialTheme.typography.titleMedium, color = rgb(InkGold.TEXT_STRONG), modifier = Modifier.semantics { heading() })
        Text(body, style = MaterialTheme.typography.bodyMedium)
        if (action != null) Button(onAction, Modifier.heightIn(min = 48.dp)) { Text(action) }
    }
}

@Suppress("LongParameterList")
private fun androidx.compose.foundation.lazy.LazyListScope.content(
    d: MoneyData,
    config: uniffi.anyleap_proto.MoneyConfigWire?,
    periodIx: Int,
    onPeriod: (Int) -> Unit,
    directionIx: Int,
    onDirection: (Int) -> Unit,
    currency: String?,
    onCurrency: (String?) -> Unit,
    source: String?,
    onSource: (String?) -> Unit,
    onMore: () -> Unit,
    onOpen: (MoneyRow) -> Unit,
    hasHandRows: Boolean,
    onDismissBill: (MoneyRow) -> Unit,
) {
    val s = d.summary
    val cur = s.currency ?: ""
    item(key = "period") {
        Row(Modifier.fillMaxWidth().semantics { contentDescription = "Period" }, Arrangement.spacedBy(8.dp)) {
            PERIODS.forEachIndexed { i, p ->
                FilterChip(
                    selected = i == periodIx, onClick = { onPeriod(i) },
                    label = { Text(p.label) },
                    modifier = Modifier.weight(1f).heightIn(min = 48.dp),
                )
            }
        }
    }
    if (showCurrencyChoice(s.currencies)) item(key = "currency") {
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(Modifier.horizontalScrollRow(), Arrangement.spacedBy(8.dp)) {
                s.currencies.forEach { c ->
                    FilterChip(c == s.currency, { onCurrency(c) }, { Text(c) }, Modifier.heightIn(min = 48.dp))
                }
            }
            Muted("Currencies are never added together.")
        }
    }
    // No currency: every row is left out, so there is nothing to add up.
    if (s.currency != null) item(key = "totals") {
        InkCard {
            Muted("Net")
            Text(
                formatSigned(s.netMinor, MONEY_SCALE, cur),
                style = MaterialTheme.typography.headlineMedium.copy(fontWeight = FontWeight.SemiBold),
                color = rgb(InkGold.TEXT_STRONG),
                modifier = Modifier.semantics { contentDescription = "Net, " + spokenAmount(s.netMinor, MONEY_SCALE, cur) },
            )
            Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(12.dp)) {
                Column(Modifier.weight(1f)) {
                    Muted("In")
                    Text(
                        "+" + formatAmount(s.inMinor, MONEY_SCALE, cur), color = rgb(InkGold.SUCCESS),
                        modifier = Modifier.semantics { contentDescription = "In, " + spokenAmount(s.inMinor, MONEY_SCALE, cur) },
                    )
                }
                Column(Modifier.weight(1f)) {
                    Muted("Out")
                    Text(
                        MINUS + formatAmount(s.outMinor, MONEY_SCALE, cur), color = rgb(InkGold.TEXT_STRONG),
                        modifier = Modifier.semantics { contentDescription = "Out, " + spokenAmount(-s.outMinor, MONEY_SCALE, cur) },
                    )
                }
            }
            s.largeIncomes.firstOrNull()?.let { big ->
                val more = s.largeIncomes.size - 1
                val line = "Large income: ${big.sourceLabel ?: big.appLabel} " + formatSigned(big.signedMinor, big.scale.toInt(), big.currency) +
                    if (more > 0) " (+$more more)" else ""
                Text(line, color = rgb(InkGold.GOLD_400), style = MaterialTheme.typography.bodyMedium)
            }
        }
    }
    if (s.reviewCount > 0u) item(key = "review") {
        val n = s.reviewCount.toInt()
        val on = DIRECTION_FILTERS[directionIx].value == MoneyDirectionFilter.NEEDS_REVIEW
        Surface(
            color = rgb(InkGold.WARNING_BG),
            shape = RoundedCornerShape(12.dp),
            border = BorderStroke(1.dp, rgb(InkGold.WARNING)),
            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(RoundedCornerShape(12.dp)).clickable(role = Role.Button) {
                onDirection(DIRECTION_FILTERS.indexOfFirst { it.value == toggleReview(DIRECTION_FILTERS[directionIx].value) })
            },
        ) {
            Row(Modifier.padding(horizontal = 14.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    if (on) "Showing $n ${if (n == 1) "item" else "items"} to review. Show all" else "$n ${if (n == 1) "item" else "items"} to review",
                    color = rgb(InkGold.WARNING),
                )
            }
        }
    }
    item(key = "bars") { BarsCard(s) }
    if (s.categories.isNotEmpty()) item(key = "categories") {
        InkCard {
            Text("Spending by category", style = MaterialTheme.typography.titleSmall, color = rgb(InkGold.TEXT_STRONG), modifier = Modifier.semantics { heading() })
            topCategories(s.categories).forEach { c ->
                Column(Modifier.fillMaxWidth().padding(top = 4.dp).semantics(mergeDescendants = true) {
                    contentDescription = "${c.category.ifBlank { "Uncategorized" }}, ${spokenAmount(-c.totalMinor, MONEY_SCALE, cur).removePrefix("minus ")}, ${c.sharePct} percent"
                }) {
                    // Two lines, so a long name and the amount never push each other out at a large font size.
                    Text(c.category.ifBlank { "Uncategorized" })
                    Text("${formatAmount(c.totalMinor, MONEY_SCALE, cur)} · ${c.sharePct}%", style = MaterialTheme.typography.bodySmall)
                    Box(Modifier.fillMaxWidth().height(6.dp).clip(RoundedCornerShape(3.dp)).background(rgb(InkGold.INK_800))) {
                        Box(Modifier.fillMaxWidth((c.sharePct.toInt().coerceIn(2, 100)) / 100f).height(6.dp).background(rgb(InkGold.GOLD_400)))
                    }
                }
            }
        }
    }
    item(key = "filters") {
        InkCard {
            Text(
                if (DIRECTION_FILTERS[directionIx].value == MoneyDirectionFilter.NEEDS_REVIEW) "To review" else "Transactions",
                style = MaterialTheme.typography.titleSmall, color = rgb(InkGold.TEXT_STRONG), modifier = Modifier.semantics { heading() },
            )
            Row(Modifier.horizontalScrollRow(), Arrangement.spacedBy(8.dp)) {
                DIRECTION_FILTERS.forEachIndexed { i, f ->
                    FilterChip(i == directionIx, { onDirection(i) }, { Text(f.label) }, Modifier.heightIn(min = 48.dp))
                }
            }
            SourceFilter(config, hasHandRows, source, onSource)
        }
    }
    if (d.rows.isEmpty()) item(key = "none") {
        Text("No matching transactions in this period.", Modifier.fillMaxWidth().padding(vertical = 16.dp), style = MaterialTheme.typography.bodyMedium)
    }
    val now = System.currentTimeMillis()
    val offset = TimeZone.getDefault().getOffset(now) / 60_000
    val large = s.largeIncomes.map { it.id }.toSet()
    items(d.rows, key = { it.id }) { row ->
        val v = rowView(row, now, offset, large)
        TransactionRow(v, row, onOpen, onDismissBill)
    }
    if (d.more) item(key = "more") {
        OutlinedButton(onMore, Modifier.fillMaxWidth().heightIn(min = 48.dp)) { Text("Show more") }
    }
}

@Composable
private fun Modifier.horizontalScrollRow(): Modifier = this.fillMaxWidth().horizontalScroll(rememberScrollState())

@Composable
private fun SourceFilter(config: uniffi.anyleap_proto.MoneyConfigWire?, hasHandRows: Boolean, source: String?, onSource: (String?) -> Unit) {
    val apps = config?.apps.orEmpty().flatMap { app -> app.sources.map { sourceKey(app.`package`, it.id) to (it.label ?: kindOf(it.sourceType).label) } }
    val options = if (hasHandRows) apps + (MANUAL_SOURCE to MANUAL_LABEL) else apps
    if (options.isEmpty()) return
    var open by remember { mutableStateOf(false) }
    val current = options.firstOrNull { it.first == source }?.second ?: "All sources"
    Box {
        OutlinedButton({ open = true }, Modifier.heightIn(min = 48.dp).semantics { contentDescription = "Source: $current" }) { Text(current) }
        DropdownMenu(open, { open = false }) {
            DropdownMenuItem(text = { Text("All sources") }, onClick = { open = false; onSource(null) })
            options.forEach { (key, label) -> DropdownMenuItem(text = { Text(label) }, onClick = { open = false; onSource(key) }) }
        }
    }
}

@Composable
private fun BarsCard(s: MoneySummary) {
    val cur = s.currency ?: return
    val bars = dailyBars(s.daily, cur)
    InkCard {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text("Daily in and out", Modifier.weight(1f), style = MaterialTheme.typography.titleSmall, color = rgb(InkGold.TEXT_STRONG))
            Legend(InkGold.SUCCESS, "In")
            Box(Modifier.width(10.dp))
            Legend(InkGold.MIST_300, "Out")
        }
        // One spoken summary for the whole chart: the bars alone say nothing to a screen reader.
        Row(
            Modifier.fillMaxWidth().height(96.dp).clearAndSetSemantics { contentDescription = barsDescription(s.daily, cur) },
            Arrangement.spacedBy(6.dp), Alignment.Bottom,
        ) {
            bars.forEach { b ->
                Column(Modifier.weight(1f).fillMaxSize(), Arrangement.Bottom, Alignment.CenterHorizontally) {
                    Row(Modifier.fillMaxWidth().weight(1f), Arrangement.spacedBy(2.dp), Alignment.Bottom) {
                        Box(Modifier.weight(1f).fillMaxWidth().fillMaxHeight(b.inFraction.coerceAtLeast(0.001f)).background(rgb(InkGold.SUCCESS), RoundedCornerShape(topStart = 3.dp, topEnd = 3.dp)))
                        Box(Modifier.weight(1f).fillMaxWidth().fillMaxHeight(b.outFraction.coerceAtLeast(0.001f)).background(rgb(InkGold.MIST_300), RoundedCornerShape(topStart = 3.dp, topEnd = 3.dp)))
                    }
                }
            }
        }
        Row(Modifier.fillMaxWidth().clearAndSetSemantics { }, Arrangement.spacedBy(6.dp)) {
            // One letter for every day as soon as one full label does not fit (large text); the spoken summary keeps full names.
            var short by remember { mutableStateOf(false) }
            bars.forEach {
                Text(
                    if (short) it.label.take(1) else it.label, Modifier.weight(1f), style = MaterialTheme.typography.labelSmall,
                    color = rgb(InkGold.TEXT_MUTED), maxLines = 1, softWrap = false, overflow = TextOverflow.Clip,
                    textAlign = TextAlign.Center,
                    onTextLayout = { r -> if (r.hasVisualOverflow) short = true },
                )
            }
        }
    }
}

@Composable
private fun Legend(color: Long, label: String) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        Box(Modifier.size(10.dp).background(rgb(color), RoundedCornerShape(2.dp)))
        Text(label, style = MaterialTheme.typography.labelMedium)
    }
}

@Composable
private fun TransactionRow(v: RowView, row: MoneyRow, onOpen: (MoneyRow) -> Unit, onDismissBill: (MoneyRow) -> Unit) {
    val base = Modifier.fillMaxWidth().heightIn(min = 56.dp)
    Column {
        Row(
            (if (v.isBill) base else base.clickable(onClickLabel = if (row.byHand) "Edit" else "Change how this is counted", role = Role.Button) { onOpen(row) })
                .padding(vertical = 8.dp)
                .semantics(mergeDescendants = true) { contentDescription = v.description },
            Arrangement.spacedBy(10.dp), Alignment.CenterVertically,
        ) {
            val amount: @Composable () -> Unit = {
                Text(
                    v.amount,
                    color = if (row.signedMinor > 0) rgb(InkGold.SUCCESS) else rgb(InkGold.TEXT_STRONG),
                    style = MaterialTheme.typography.bodyMedium,
                )
            }
            val text: @Composable (Modifier) -> Unit = { m ->
                Column(m) {
                    Text(v.title, color = rgb(InkGold.TEXT_STRONG), fontWeight = FontWeight.Medium)
                    Muted(v.subtitle)
                    if (v.tag != null) {
                        Surface(color = rgb(InkGold.INK_800), shape = RoundedCornerShape(6.dp)) {
                            Text(v.tag, Modifier.padding(horizontal = 7.dp, vertical = 1.dp), style = MaterialTheme.typography.labelSmall)
                        }
                    }
                }
            }
            // At a very large font size the amount goes under the name instead of squeezing it.
            if (LocalDensity.current.fontScale >= 1.5f) {
                Column(Modifier.weight(1f)) {
                    text(Modifier)
                    amount()
                }
            } else {
                text(Modifier.weight(1f))
                amount()
            }
        }
        if (v.isBill) OutlinedButton({ onDismissBill(row) }, Modifier.heightIn(min = 48.dp)) { Text("Dismiss") }
        HorizontalDivider(color = rgb(InkGold.INK_800))
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun TransactionSheet(
    row: MoneyRow,
    pcCount: Int,
    onDismiss: () -> Unit,
    onChoose: (TxClassification?) -> Unit,
    onNickname: (String) -> Unit,
) {
    val now = System.currentTimeMillis()
    val offset = TimeZone.getDefault().getOffset(now) / 60_000
    val v = rowView(row, now, offset, emptySet())
    var nick by remember(row.id) { mutableStateOf(row.subAccountNickname.orEmpty()) }
    ModalBottomSheet(onDismiss) {
        Column(Modifier.padding(horizontal = 16.dp).padding(bottom = 24.dp), Arrangement.spacedBy(8.dp)) {
            Text(
                v.amount, style = MaterialTheme.typography.headlineSmall, color = rgb(InkGold.TEXT_STRONG),
                modifier = Modifier.semantics { contentDescription = v.title + ", " + spokenAmount(row.signedMinor, row.scale.toInt(), row.currency) },
            )
            Muted(v.title + " · " + v.subtitle)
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
            if (row.subAccount != null) {
                OutlinedTextField(
                    nick, { nick = it }, Modifier.fillMaxWidth(), singleLine = true,
                    label = { Text("Name of this card or account") },
                )
                OutlinedButton({ onNickname(nick) }, Modifier.heightIn(min = 48.dp)) { Text("Save name") }
            }
            choiceNote(pcCount)?.let { Muted(it) }
        }
    }
}
