package dev.anyleap.companion.ui.pair

import android.Manifest
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.anyleap.companion.data.SessionState
import dev.anyleap.companion.CompanionApp
import android.content.pm.PackageManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import dev.anyleap.companion.R
import dev.anyleap.companion.platform.Link
import dev.anyleap.companion.ui.InkCard
import dev.anyleap.companion.ui.LineIcon
import dev.anyleap.companion.ui.Muted
import dev.anyleap.companion.ui.theme.InkGold
import dev.anyleap.companion.ui.theme.rgb
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.anyleap_proto.LinkException
import uniffi.anyleap_proto.PairProof
import uniffi.anyleap_proto.PcBeaconInfo
import uniffi.anyleap_proto.PcTarget
import uniffi.anyleap_proto.parsePairingQr
import uniffi.anyleap_proto.shortCode

/** Pairing by QR or PIN. [onBack] is null when there is nowhere to go back to. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PairScreen(link: Link, onBack: (() -> Unit)?, onPaired: (PcTarget) -> Unit) {
    var usePin by rememberSaveable { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var target by remember { mutableStateOf<PcTarget?>(null) }
    var pin by rememberSaveable { mutableStateOf("") }
    // A scanned code waits here for the user. Not saved: a recreated screen scans again.
    var scan by remember { mutableStateOf(Scan()) }
    val scope = rememberCoroutineScope()

    fun pair(to: PcTarget, proof: PairProof) {
        busy = true
        error = null
        scope.launch {
            try {
                onPaired(link.pair(to, proof))
            } catch (e: LinkException) {
                error = pairingError(e, qr = proof is PairProof.QrToken)
                busy = false
                if (canRescan(e)) {
                    // A pause, so a code still in view is not retried at once.
                    delay(3000)
                    scan = scan.rearm()
                }
            } finally {
                busy = false
            }
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("Pair with a PC") },
                navigationIcon = {
                    if (onBack != null) {
                        IconButton(onBack, Modifier.semantics { contentDescription = "Back" }) { LineIcon(R.drawable.ic_back) }
                    }
                },
            )
        },
        bottomBar = {
            if (usePin) {
                Button(
                    onClick = { target?.let { pair(it, PairProof.Pin(pin)) } },
                    enabled = canPair(target != null, pin, busy),
                    modifier = Modifier.fillMaxWidth().navigationBarsPadding().imePadding().padding(horizontal = 16.dp, vertical = 8.dp),
                ) { Text(if (busy) "Pairing…" else "Codes match, pair") }
            }
        },
    ) { padding ->
        Column(
            Modifier
                .fillMaxSize()
                .padding(padding)
                .consumeWindowInsets(padding)
                .imePadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp),
            Arrangement.spacedBy(12.dp),
        ) {
            SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                listOf("Scan QR", "Enter PIN").forEachIndexed { i, label ->
                    SegmentedButton(
                        selected = usePin == (i == 1),
                        onClick = { usePin = i == 1; error = null },
                        shape = SegmentedButtonDefaults.itemShape(i, 2),
                    ) { Text(label) }
                }
            }
            if (usePin) {
                PinPairing(link, target, { target = it; error = null }, pin, { pin = it; error = null }, error)
            } else {
                QrPairingView(
                    busy = busy,
                    error = error,
                    onText = { text -> scan = scan.read(text, busy, ::parsePairingQr) },
                    onUsePin = { usePin = true; error = null },
                )
            }
        }
    }

    scan.pending?.let { found ->
        fun cancel() {
            scan = scan.cancel()
            // A pause, or the code still in view would open this again at once.
            scope.launch {
                delay(3000)
                scan = scan.rearm()
            }
        }
        AlertDialog(
            onDismissRequest = ::cancel,
            title = { Text(confirmTitle(found.target.name)) },
            text = {
                Text(
                    confirmText(found.target.hosts, found.target.port, shortCode(found.target.fingerprint)),
                    Modifier.verticalScroll(rememberScrollState()),
                )
            },
            confirmButton = {
                TextButton({
                    val (next, chosen) = scan.confirm()
                    scan = next
                    chosen?.let { pair(it.target, PairProof.QrToken(it.token)) }
                }) { Text("Codes match, pair") }
            },
            dismissButton = { TextButton(::cancel) { Text("Cancel") } },
        )
    }
}

@Composable
private fun ErrorText(text: String) = Text(text, color = MaterialTheme.colorScheme.error)

@Composable
private fun ColumnScope.QrPairingView(busy: Boolean, error: String?, onText: (String) -> Unit, onUsePin: () -> Unit) {
    val context = LocalContext.current
    var allowed by remember {
        mutableStateOf(ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED)
    }
    var asked by rememberSaveable { mutableStateOf(false) }
    val request = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { allowed = it }
    // Asked here, the first time it is needed, not during setup.
    LaunchedEffect(Unit) {
        if (!allowed && !asked) {
            asked = true
            request.launch(Manifest.permission.CAMERA)
        }
    }
    // A PC's camera session has the camera: two users of it would take it from each other.
    val camera by (context.applicationContext as CompanionApp).camera.state.collectAsStateWithLifecycle()
    if (camera is SessionState.Running) {
        Text("A PC is using the camera, so it can't scan now.")
        FilledTonalButton(onUsePin) { Text("Enter PIN instead") }
    } else if (allowed) {
        Box(
            Modifier
                .fillMaxWidth()
                .aspectRatio(1f)
                .clip(RoundedCornerShape(16.dp))
                .semantics { contentDescription = "Camera viewfinder" },
            Alignment.Center,
        ) {
            QrScanner(onText, Modifier.fillMaxSize())
            Box(Modifier.fillMaxSize(0.65f).border(2.dp, rgb(InkGold.GOLD_400), RoundedCornerShape(12.dp)))
            if (busy) CircularProgressIndicator()
        }
        error?.let { ErrorText(it) }
        Text("Open AnyLeap on your PC → Pair Device → Phone", Modifier.fillMaxWidth(), textAlign = TextAlign.Center)
        Muted("Point the camera at the code on the PC screen.", Modifier.align(Alignment.CenterHorizontally))
    } else {
        Text("AnyLeap can't use the camera, so it can't scan the code.")
        FilledTonalButton(onUsePin) { Text("Enter PIN instead") }
    }
}

@Composable
private fun PinPairing(
    link: Link,
    target: PcTarget?,
    onTarget: (PcTarget?) -> Unit,
    pin: String,
    onPin: (String) -> Unit,
    error: String?,
) {
    var found by remember { mutableStateOf<List<PcBeaconInfo>?>(null) }
    var manual by rememberSaveable { mutableStateOf(false) }
    val owner = LocalLifecycleOwner.current
    // Listen only while this view is on screen.
    LaunchedEffect(owner) {
        owner.lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            while (true) {
                val round = link.discover(3).sortedBy { it.name }
                // Keep the last list over one silent round, so rows do not flicker away.
                if (round.isNotEmpty() || found == null) found = round
                delay(500)
            }
        }
    }

    Muted("PCs on this network")
    val pcs = found
    when {
        pcs == null -> Muted("Looking…")
        pcs.isEmpty() -> Muted("No PCs found")
        else -> pcs.forEach { pc ->
            val chosen = target?.fingerprint == pc.fingerprint
            InkCard(
                Modifier
                    .clickable { onTarget(PcTarget(pc.pcId, pc.name, listOf(pc.host), pc.port, pc.fingerprint)) }
                    .semantics { selected = chosen },
            ) {
                Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
                    LineIcon(R.drawable.ic_pc)
                    Column(Modifier.weight(1f)) {
                        Text(pc.name, style = MaterialTheme.typography.titleSmall)
                        Muted(pc.host)
                    }
                    if (chosen) LineIcon(R.drawable.ic_check)
                }
            }
        }
    }

    if (target != null) {
        // Shown before the PIN can leave the phone: the user compares it with the PC.
        Text("Check that your PC shows\n${wrappableCode(shortCode(target.fingerprint))}", color = rgb(InkGold.MIST_300))
        Muted("6-digit PIN shown on ${target.name}")
        PinBoxes(pin, onPin)
    }
    error?.let { ErrorText(it) }

    if (manual) {
        ManualAddress(link, onTarget)
    } else {
        TextButton({ manual = true }) { Text("Enter address manually") }
    }
}

@Composable
private fun PinBoxes(pin: String, onPin: (String) -> Unit) {
    BasicTextField(
        value = pin,
        onValueChange = { new -> onPin(new.filter { it in '0'..'9' }.take(6)) },
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.NumberPassword),
        singleLine = true,
        modifier = Modifier.semantics { contentDescription = "PIN, ${pin.length} of 6 digits entered" },
        decorationBox = {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                repeat(6) { i ->
                    Box(
                        Modifier
                            .weight(1f)
                            .height(52.dp)
                            .border(
                                BorderStroke(1.dp, rgb(if (i == pin.length) InkGold.GOLD_400 else InkGold.INK_700)),
                                RoundedCornerShape(10.dp),
                            ),
                        Alignment.Center,
                    ) {
                        Text(pin.getOrNull(i)?.toString() ?: "", style = MaterialTheme.typography.titleLarge)
                    }
                }
            }
        },
    )
}

@Composable
private fun ManualAddress(link: Link, onTarget: (PcTarget?) -> Unit) {
    var address by rememberSaveable { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    val parsed = parseAddress(address)

    OutlinedTextField(
        value = address,
        onValueChange = { address = it; error = null; onTarget(null) },
        label = { Text("PC address") },
        placeholder = { Text("192.168.1.20") },
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
        singleLine = true,
        modifier = Modifier.fillMaxWidth(),
    )
    FilledTonalButton(
        enabled = parsed != null && !busy,
        onClick = {
            val (host, port) = parsed ?: return@FilledTonalButton
            busy = true
            scope.launch {
                try {
                    val fingerprint = link.fingerprintOf(host, port)
                    // Same rule as the PC's own id: the first 16 hex characters.
                    onTarget(PcTarget(fingerprint.take(16), host, listOf(host), port.toUShort(), fingerprint))
                } catch (e: LinkException) {
                    error = pairingError(e, qr = false)
                } finally {
                    busy = false
                }
            }
        },
    ) { Text(if (busy) "Connecting…" else "Find PC") }
    error?.let { ErrorText(it) }
}
