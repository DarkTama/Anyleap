package dev.anyleap.companion.ui.flex

import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Slider
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.anyleap.companion.R
import dev.anyleap.companion.data.DIM_SAVE_ERROR
import dev.anyleap.companion.data.MAX_WALLPAPER_DIM
import dev.anyleap.companion.data.MIN_WALLPAPER_DIM
import dev.anyleap.companion.data.WALLPAPER_LABEL_SHADE_ALPHA
import dev.anyleap.companion.data.WALLPAPER_RESIZE_DEBOUNCE_MS
import dev.anyleap.companion.data.WallpaperStore
import dev.anyleap.companion.data.clampDimPercent
import dev.anyleap.companion.data.flexLine
import dev.anyleap.companion.data.needsLabelShade
import dev.anyleap.companion.data.wallpaperErrorText
import dev.anyleap.companion.platform.DecodedWallpaper
import dev.anyleap.companion.platform.OverviewCollector
import dev.anyleap.companion.platform.WallpaperBitmapCache
import dev.anyleap.companion.platform.WallpaperImporter
import dev.anyleap.companion.ui.InkCard
import dev.anyleap.companion.ui.LineIcon
import dev.anyleap.companion.ui.Muted
import dev.anyleap.companion.ui.theme.InkGold
import dev.anyleap.companion.ui.theme.rgb
import kotlin.math.max
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** Companion settings page for AnyFlex: wallpaper, dim overlay, reset, and device support. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FlexSettingsScreen(
    store: WallpaperStore,
    cache: WallpaperBitmapCache,
    onBack: () -> Unit,
) {
    BackHandler(onBack = onBack)
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val state by store.state.collectAsStateWithLifecycle()
    val importer = remember(context, store, cache) {
        WallpaperImporter(context.applicationContext, store, cache)
    }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var dimDraft by remember(state.dimPercent) { mutableIntStateOf(clampDimPercent(state.dimPercent)) }

    val pick = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        busy = true
        error = null
        scope.launch {
            val result = importer.importFromUri(uri)
            busy = false
            error = wallpaperErrorText(result)
        }
    }

    val flexStatus by produceState<String?>(null) {
        value = withContext(Dispatchers.IO) { flexLine(OverviewCollector(context.applicationContext).flex()) }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text("AnyFlex") },
                navigationIcon = {
                    IconButton(onBack, Modifier.semantics { contentDescription = "Back" }) {
                        LineIcon(R.drawable.ic_back)
                    }
                },
            )
        },
    ) { padding ->
        LazyColumn(
            Modifier.fillMaxSize().consumeWindowInsets(padding).padding(horizontal = 16.dp),
            contentPadding = padding,
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            item(key = "wallpaper") {
                InkCard {
                    Text("Wallpaper", style = MaterialTheme.typography.titleSmall)
                    WallpaperPreview(
                        hasWallpaper = state.hasWallpaper,
                        revision = state.revision,
                        dimPercent = dimDraft,
                        cache = cache,
                    )
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Button(
                            onClick = {
                                error = null
                                try {
                                    pick.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
                                } catch (_: Exception) {
                                    error = "Could not open the photo picker on this phone."
                                }
                            },
                            enabled = !busy,
                        ) {
                            Text(if (state.hasWallpaper) "Change picture" else "Choose picture")
                        }
                        if (state.hasWallpaper) {
                            OutlinedButton(
                                onClick = {
                                    error = null
                                    busy = true
                                    scope.launch {
                                        val ok = withContext(Dispatchers.IO) { store.reset() }
                                        if (ok) cache.clear()
                                        busy = false
                                        if (!ok) error = "Could not remove the wallpaper."
                                    }
                                },
                                enabled = !busy,
                            ) {
                                Text("Back to default")
                            }
                        }
                    }
                    if (busy) {
                        Muted("Saving picture\u2026", Modifier.semantics { liveRegion = LiveRegionMode.Polite })
                    }
                    error?.let { msg ->
                        Text(
                            msg,
                            Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                            color = rgb(InkGold.WARNING),
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                    Muted("Kept on this phone only. Separate from your phone's wallpaper and left out of backups.")
                }
            }
            item(key = "dim") {
                InkCard {
                    Row(
                        Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text("Dim", style = MaterialTheme.typography.titleSmall)
                        Text(
                            "$dimDraft%",
                            color = rgb(InkGold.TEXT),
                            style = TextStyle(fontSize = 14.sp, fontFeatureSettings = "tnum"),
                        )
                    }
                    Slider(
                        value = dimDraft.toFloat(),
                        onValueChange = { dimDraft = clampDimPercent(it.roundToInt()) },
                        onValueChangeFinished = {
                            val next = dimDraft
                            scope.launch {
                                val ok = withContext(Dispatchers.IO) { store.setDim(next) }
                                if (ok) {
                                    if (error == DIM_SAVE_ERROR) error = null
                                } else {
                                    dimDraft = clampDimPercent(store.state.value.dimPercent)
                                    error = DIM_SAVE_ERROR
                                }
                            }
                        },
                        valueRange = MIN_WALLPAPER_DIM.toFloat()..MAX_WALLPAPER_DIM.toFloat(),
                        modifier = Modifier.semantics { contentDescription = "Dim wallpaper" },
                    )
                    Muted("Darkens the picture so clock and app names stay easy to read.")
                }
            }
            item(key = "support") {
                InkCard {
                    Text("This phone", style = MaterialTheme.typography.titleSmall)
                    flexStatus?.let { Muted(it) }
                }
            }
        }
    }
}

@Composable
private fun WallpaperPreview(
    hasWallpaper: Boolean,
    revision: Long,
    dimPercent: Int,
    cache: WallpaperBitmapCache,
) {
    val shape = RoundedCornerShape(12.dp)
    BoxWithConstraints(
        Modifier
            .fillMaxWidth()
            .height(148.dp)
            .clip(shape)
            .border(1.dp, rgb(InkGold.INK_700), shape)
            .background(rgb(InkGold.INK_950)),
    ) {
        val density = LocalDensity.current
        val wPx = with(density) { maxWidth.roundToPx() }
        val hPx = with(density) { maxHeight.roundToPx() }
        val bgBrush = remember(wPx, hPx) {
            Brush.radialGradient(
                0f to rgb(InkGold.INK_800),
                0.45f to rgb(InkGold.INK_900),
                1f to rgb(InkGold.INK_950),
                center = Offset(wPx * 0.2f, 0f),
                radius = max(wPx.toFloat(), hPx.toFloat()) * 1.15f,
            )
        }
        val cacheHolder = remember { Any() }
        DisposableEffect(cache) {
            onDispose { cache.unbind(cacheHolder) }
        }
        var shown by remember { mutableStateOf<Pair<Long, DecodedWallpaper>?>(null) }
        LaunchedEffect(hasWallpaper, revision, wPx, hPx) {
            if (!hasWallpaper) {
                cache.unbind(cacheHolder)
                shown = null
                return@LaunchedEffect
            }
            if (shown?.first == revision) {
                delay(WALLPAPER_RESIZE_DEBOUNCE_MS)
            }
            val loaded = cache.load(revision, wPx, hPx)
            if (loaded != null) {
                cache.bind(cacheHolder, loaded.key)
                shown = revision to loaded
            }
        }
        val current = if (hasWallpaper && shown?.first == revision) shown?.second else null
        val dimFraction = clampDimPercent(dimPercent) / 100f
        val shade = remember(hasWallpaper, dimPercent, current) {
            current != null && needsLabelShade(hasWallpaper, dimPercent, current.samplePixels)
        }

        Box(Modifier.fillMaxSize().background(bgBrush)) {
            if (current != null) {
                Image(
                    bitmap = current.bitmap,
                    contentDescription = null,
                    contentScale = ContentScale.Crop,
                    alignment = Alignment.Center,
                    modifier = Modifier.fillMaxSize(),
                )
                if (dimFraction > 0f) {
                    Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = dimFraction)))
                }
            }
            Text(
                text = "App name",
                color = rgb(InkGold.TEXT),
                fontSize = 13.sp,
                fontWeight = FontWeight.Medium,
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .padding(bottom = 14.dp)
                    .then(
                        if (shade) {
                            Modifier
                                .background(rgb(InkGold.INK_950).copy(alpha = WALLPAPER_LABEL_SHADE_ALPHA), RoundedCornerShape(6.dp))
                                .padding(horizontal = 8.dp, vertical = 2.dp)
                        } else {
                            Modifier
                        },
                    ),
            )
        }
    }
}
