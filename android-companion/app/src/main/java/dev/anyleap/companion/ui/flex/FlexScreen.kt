package dev.anyleap.companion.ui.flex

import android.content.ComponentName
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.drawable.Drawable
import android.text.format.DateFormat
import android.util.LruCache
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.hoverable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.interaction.collectIsHoveredAsState
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.PointerType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.editableText
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.anyleap.companion.R
import dev.anyleap.companion.data.FlexApp
import dev.anyleap.companion.data.FlexInput
import dev.anyleap.companion.data.FlexState
import dev.anyleap.companion.data.MAX_WALLPAPER_DIM
import dev.anyleap.companion.data.MIN_WALLPAPER_DIM
import dev.anyleap.companion.data.WALLPAPER_LABEL_SHADE_ALPHA
import dev.anyleap.companion.data.WALLPAPER_RESIZE_DEBOUNCE_MS
import dev.anyleap.companion.data.WallpaperState
import dev.anyleap.companion.data.clampDimPercent
import dev.anyleap.companion.data.effectiveSelection
import dev.anyleap.companion.data.favouriteApps
import dev.anyleap.companion.data.isSheetVisible
import dev.anyleap.companion.data.needsLabelShade
import dev.anyleap.companion.data.searchApps
import dev.anyleap.companion.platform.DecodedWallpaper
import dev.anyleap.companion.platform.WallpaperBitmapCache
import dev.anyleap.companion.ui.theme.InkGold
import dev.anyleap.companion.ui.theme.rgb
import java.util.Date
import java.util.Locale
import kotlin.math.max
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

private val FlexEase = CubicBezierEasing(0.23f, 1f, 0.32f, 1f)
private val TileMinWidth = 92.dp
private val FavTileMaxWidth = 110.dp
private val GridGap = 8.dp
private val IconSize = 52.dp
private val NarrowDockBreakpoint = 420.dp
private val WideSheetBreakpoint = 700.dp

/** LRU cache for decoded launcher icons, keyed by flattened component name. */
class FlexIconCache(private val context: Context, maxEntries: Int = 120) {
    private val cache = LruCache<String, ImageBitmap>(maxEntries)

    fun clear() {
        cache.evictAll()
    }

    suspend fun load(component: String, sizePx: Int): ImageBitmap? {
        cache.get(component)?.let { return it }
        val clamped = sizePx.coerceIn(96, 192)
        val bitmap = withContext(Dispatchers.IO) {
            val parsed = ComponentName.unflattenFromString(component) ?: return@withContext null
            val drawable = runCatching { context.packageManager.getActivityIcon(parsed) }.getOrNull()
                ?: return@withContext null
            drawableToBitmap(drawable, clamped).asImageBitmap()
        } ?: return null
        cache.put(component, bitmap)
        return bitmap
    }
}

private fun drawableToBitmap(drawable: Drawable, sizePx: Int): Bitmap {
    val bmp = Bitmap.createBitmap(sizePx, sizePx, Bitmap.Config.ARGB_8888)
    val canvas = Canvas(bmp)
    drawable.setBounds(0, 0, sizePx, sizePx)
    drawable.draw(canvas)
    return bmp
}

private fun gridColumns(width: Dp, minCell: Dp, gap: Dp): Int =
    ((width.value + gap.value) / (minCell.value + gap.value)).toInt().coerceAtLeast(1)

private fun Modifier.flexFocusRing(focused: Boolean, cornerRadius: Dp): Modifier =
    if (focused) border(2.dp, rgb(InkGold.GOLD_400), RoundedCornerShape(cornerRadius)) else this

@Composable
fun FlexScreen(
    apps: List<FlexApp>,
    favourites: List<String>,
    state: FlexState,
    iconCache: FlexIconCache,
    wallpaper: WallpaperState,
    wallpaperCache: WallpaperBitmapCache,
    wallpaperBusy: Boolean,
    wallpaperError: String?,
    wallpaperPanelOpen: Boolean,
    configVersion: Int,
    launchError: String?,
    onDismissError: () -> Unit,
    onInput: (FlexInput) -> Unit,
    onLaunch: (String) -> Unit,
    onToggleFavourite: (String) -> Unit,
    onWallpaperPanelOpenChange: (Boolean) -> Unit,
    onPickWallpaper: () -> Unit,
    onSetDim: (Int, (Boolean) -> Unit) -> Unit,
    onResetWallpaper: () -> Unit,
    onDismissWallpaperError: () -> Unit,
    onHomeColumnsChanged: (Int) -> Unit,
    onSheetColumnsChanged: (Int) -> Unit,
) {
    val favSet = remember(favourites) { favourites.toHashSet() }
    val favApps = remember(apps, favourites) { favouriteApps(apps, favourites) }
    val sheetVisible = isSheetVisible(state)
    val searching = state.query.isNotBlank()
    val sheetApps = remember(apps, state.query) {
        if (searching) searchApps(apps, state.query) else apps
    }
    val selected = effectiveSelection(state, if (sheetVisible) sheetApps else favApps)
    var hasHoverPointer by remember { mutableStateOf(false) }
    var dimDraft by remember(wallpaper.dimPercent) { mutableIntStateOf(clampDimPercent(wallpaper.dimPercent)) }
    LaunchedEffect(sheetVisible) {
        if (sheetVisible && wallpaperPanelOpen) onWallpaperPanelOpenChange(false)
    }

    BoxWithConstraints(
        Modifier
            .fillMaxSize()
            .background(rgb(InkGold.INK_950))
            .pointerInput(Unit) {
                awaitPointerEventScope {
                    while (true) {
                        val event = awaitPointerEvent(PointerEventPass.Initial)
                        when (event.changes.firstOrNull()?.type) {
                            PointerType.Mouse -> hasHoverPointer = true
                            PointerType.Touch -> hasHoverPointer = false
                            else -> Unit
                        }
                    }
                }
            },
    ) {
        val density = LocalDensity.current
        val wPx = with(density) { maxWidth.toPx() }
        val hPx = with(density) { maxHeight.toPx() }
        val wPxInt = with(density) { maxWidth.roundToPx() }
        val hPxInt = with(density) { maxHeight.roundToPx() }
        val bgBrush = remember(wPx, hPx) {
            Brush.radialGradient(
                0f to rgb(InkGold.INK_800),
                0.45f to rgb(InkGold.INK_900),
                1f to rgb(InkGold.INK_950),
                center = Offset(wPx * 0.2f, 0f),
                radius = max(wPx, hPx) * 1.15f,
            )
        }
        val cacheHolder = remember { Any() }
        DisposableEffect(wallpaperCache) {
            onDispose { wallpaperCache.unbind(cacheHolder) }
        }
        var shownWallpaper by remember { mutableStateOf<Pair<Long, DecodedWallpaper>?>(null) }
        LaunchedEffect(wallpaper.hasWallpaper, wallpaper.revision, wPxInt, hPxInt) {
            if (!wallpaper.hasWallpaper) {
                wallpaperCache.unbind(cacheHolder)
                shownWallpaper = null
                return@LaunchedEffect
            }
            if (shownWallpaper?.first == wallpaper.revision) {
                delay(WALLPAPER_RESIZE_DEBOUNCE_MS)
            }
            val loaded = wallpaperCache.load(wallpaper.revision, wPxInt, hPxInt)
            if (loaded != null) {
                wallpaperCache.bind(cacheHolder, loaded.key)
                shownWallpaper = wallpaper.revision to loaded
            }
        }
        val activeWallpaper = if (wallpaper.hasWallpaper && shownWallpaper?.first == wallpaper.revision) {
            shownWallpaper?.second
        } else {
            null
        }
        val dimFraction = if (activeWallpaper != null) clampDimPercent(dimDraft) / 100f else 0f
        val labelShade = remember(wallpaper.hasWallpaper, dimDraft, activeWallpaper) {
            activeWallpaper != null && needsLabelShade(wallpaper.hasWallpaper, dimDraft, activeWallpaper.samplePixels)
        }
        val narrowDock = maxWidth < NarrowDockBreakpoint
        val wideSheet = maxWidth >= WideSheetBreakpoint
        val clockSize = (maxWidth.value * 0.14f).coerceIn(44f, 84f).sp
        val containerHeight = maxHeight

        Box(Modifier.fillMaxSize().background(bgBrush)) {
            if (activeWallpaper != null) {
                Image(
                    bitmap = activeWallpaper.bitmap,
                    contentDescription = null,
                    contentScale = ContentScale.Crop,
                    alignment = Alignment.Center,
                    modifier = Modifier.fillMaxSize(),
                )
                if (dimFraction > 0f) {
                    Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = dimFraction)))
                }
            }
        Box(
            Modifier
                .fillMaxSize()
                .statusBarsPadding()
                .navigationBarsPadding(),
        ) {
            // Home layer: clock, date, and favourites. Centred when it fits, scrolls when taller.
            val homeScrollState = rememberScrollState()
            BoxWithConstraints(
                Modifier
                    .fillMaxSize()
                    .padding(bottom = 76.dp),
            ) {
                val minHomeHeight = maxHeight
                Column(
                    Modifier
                        .fillMaxSize()
                        .verticalScroll(homeScrollState)
                        .heightIn(min = minHomeHeight)
                        .clickable(
                            interactionSource = remember { MutableInteractionSource() },
                            indication = null,
                            enabled = sheetVisible,
                        ) { onInput(FlexInput.DismissSheet) }
                        .padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(28.dp, Alignment.CenterVertically),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    ClockBlock(clockSize = clockSize, configVersion = configVersion, labelShade = labelShade)
                    if (favApps.isEmpty()) {
                        Text(
                            text = "Open All apps and tap the star to add favourites.",
                            color = rgb(if (labelShade) InkGold.TEXT else InkGold.TEXT_MUTED),
                            fontSize = 14.sp,
                            textAlign = TextAlign.Center,
                            modifier = Modifier
                                .padding(horizontal = 16.dp)
                                .then(
                                    if (labelShade) {
                                        Modifier
                                            .background(
                                                rgb(InkGold.INK_950).copy(alpha = WALLPAPER_LABEL_SHADE_ALPHA),
                                                RoundedCornerShape(8.dp),
                                            )
                                            .padding(horizontal = 12.dp, vertical = 6.dp)
                                    } else {
                                        Modifier
                                    },
                                ),
                        )
                    } else {
                        BoxWithConstraints(Modifier.widthIn(max = 560.dp).fillMaxWidth()) {
                            val homeCols = gridColumns(maxWidth, TileMinWidth, GridGap).coerceAtMost(favApps.size)
                            LaunchedEffect(homeCols) { onHomeColumnsChanged(homeCols) }
                            val cellWidth = ((maxWidth - GridGap * (homeCols - 1)) / homeCols)
                                .coerceIn(TileMinWidth, FavTileMaxWidth)
                            val rows = remember(favApps, homeCols) { favApps.chunked(homeCols) }
                            Column(
                                horizontalAlignment = Alignment.CenterHorizontally,
                                verticalArrangement = Arrangement.spacedBy(GridGap),
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                for (row in rows) {
                                    Row(
                                        horizontalArrangement = Arrangement.spacedBy(GridGap, Alignment.CenterHorizontally),
                                    ) {
                                        for (app in row) {
                                            AppTile(
                                                app = app,
                                                isFav = app.component in favSet,
                                                isSelected = !sheetVisible && selected == app.component,
                                                touchOnly = !hasHoverPointer,
                                                iconCache = iconCache,
                                                onOpen = { onLaunch(app.component) },
                                                onToggleFav = { onToggleFavourite(app.component) },
                                                labelShade = labelShade,
                                                bringSelectedIntoView = true,
                                                modifier = Modifier.width(cellWidth),
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Dismiss scrim covering the home area outside the sheet when open.
            if (sheetVisible) {
                Box(
                    Modifier
                        .fillMaxSize()
                        .padding(bottom = 76.dp)
                        .clickable(
                            interactionSource = remember { MutableInteractionSource() },
                            indication = null,
                        ) { onInput(FlexInput.DismissSheet) },
                )
            }

            // All apps / search results sheet.
            AnimatedVisibility(
                visible = sheetVisible,
                enter = fadeIn(tween(180, easing = FlexEase)) +
                    slideInVertically(tween(200, easing = FlexEase)) { it / 16 },
                exit = fadeOut(tween(140, easing = FlexEase)) +
                    slideOutVertically(tween(140, easing = FlexEase)) { it / 20 },
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .then(
                        if (wideSheet) {
                            Modifier
                                .padding(bottom = 82.dp)
                                .width(640.dp)
                                .height((containerHeight - 100.dp).coerceIn(120.dp, 560.dp))
                        } else {
                            Modifier
                                .fillMaxSize()
                                .padding(start = 12.dp, end = 12.dp, top = 12.dp, bottom = 82.dp)
                        },
                    ),
            ) {
                SheetContent(
                    apps = sheetApps,
                    favSet = favSet,
                    query = state.query,
                    searching = searching,
                    selected = selected,
                    touchOnly = !hasHoverPointer,
                    iconCache = iconCache,
                    onLaunch = onLaunch,
                    onToggleFavourite = onToggleFavourite,
                    onColumnsChanged = onSheetColumnsChanged,
                )
            }

            // Brief error bar if an app is gone or refuses to start.
            if (launchError != null) {
                Surface(
                    color = rgb(InkGold.DANGER_BG),
                    shape = RoundedCornerShape(12.dp),
                    border = BorderStroke(1.dp, rgb(InkGold.DANGER)),
                    modifier = Modifier
                        .align(Alignment.TopCenter)
                        .padding(top = 12.dp, start = 16.dp, end = 16.dp)
                        .clickable(onClick = onDismissError),
                ) {
                    Text(
                        text = launchError,
                        color = rgb(InkGold.DANGER),
                        fontSize = 13.sp,
                        fontWeight = FontWeight.Medium,
                        modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                    )
                }
            }

            // Dismiss scrim covering the home area outside the wallpaper panel when open.
            if (wallpaperPanelOpen) {
                Box(
                    Modifier
                        .fillMaxSize()
                        .padding(bottom = 76.dp)
                        .clickable(
                            interactionSource = remember { MutableInteractionSource() },
                            indication = null,
                        ) { onWallpaperPanelOpenChange(false) },
                )
            }

            // Compact wallpaper controls accessible from AnyFlex itself.
            AnimatedVisibility(
                visible = wallpaperPanelOpen,
                enter = fadeIn(tween(160, easing = FlexEase)) +
                    slideInVertically(tween(180, easing = FlexEase)) { it / 16 },
                exit = fadeOut(tween(120, easing = FlexEase)) +
                    slideOutVertically(tween(120, easing = FlexEase)) { it / 20 },
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .padding(start = 16.dp, end = 16.dp, bottom = 82.dp)
                    .widthIn(max = 420.dp)
                    .fillMaxWidth()
                    .heightIn(max = (containerHeight - 100.dp).coerceAtLeast(120.dp)),
            ) {
                WallpaperPanel(
                    hasWallpaper = wallpaper.hasWallpaper,
                    dimPercent = dimDraft,
                    busy = wallpaperBusy,
                    error = wallpaperError,
                    onPick = onPickWallpaper,
                    onDimChange = { dimDraft = clampDimPercent(it) },
                    onDimCommit = {
                        val next = dimDraft
                        onSetDim(next) { ok ->
                            if (!ok) dimDraft = clampDimPercent(wallpaper.dimPercent)
                        }
                    },
                    onReset = onResetWallpaper,
                    onDismissError = onDismissWallpaperError,
                    onClose = { onWallpaperPanelOpenChange(false) },
                )
            }

            // Bottom dock: All apps button + drawn search field + Wallpaper button.
            Row(
                Modifier
                    .align(Alignment.BottomCenter)
                    .fillMaxWidth()
                    .padding(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 16.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.CenterHorizontally),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                AllAppsButton(
                    narrow = narrowDock,
                    open = sheetVisible,
                    onClick = { onInput(FlexInput.ToggleSheet) },
                )
                SearchBar(
                    query = state.query,
                    active = state.query.isNotEmpty() || sheetVisible,
                    onClick = { if (!sheetVisible) onInput(FlexInput.ToggleSheet) },
                    modifier = Modifier.weight(1f, fill = false).widthIn(max = 420.dp).fillMaxWidth(),
                )
                WallpaperButton(
                    open = wallpaperPanelOpen,
                    onClick = {
                        if (!wallpaperPanelOpen && sheetVisible) onInput(FlexInput.DismissSheet)
                        onWallpaperPanelOpenChange(!wallpaperPanelOpen)
                    },
                )
            }
        }
        }
    }
}

@Composable
private fun ClockBlock(clockSize: androidx.compose.ui.unit.TextUnit, configVersion: Int, labelShade: Boolean) {
    val context = LocalContext.current
    var nowMillis by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(configVersion) {
        nowMillis = System.currentTimeMillis()
        while (true) {
            val waitMs = 60_000L - (nowMillis % 60_000L)
            delay(waitMs.coerceAtLeast(250L))
            nowMillis = System.currentTimeMillis()
        }
    }
    val dateObj = remember(nowMillis) { Date(nowMillis) }
    val (timeText, dateText) = remember(nowMillis, configVersion) {
        val locale = Locale.getDefault()
        val is24h = DateFormat.is24HourFormat(context)
        val timePattern = DateFormat.getBestDateTimePattern(locale, if (is24h) "Hm" else "hm")
        val datePattern = DateFormat.getBestDateTimePattern(locale, "EEEEdMMMM")
        DateFormat.format(timePattern, dateObj).toString() to
            DateFormat.format(datePattern, dateObj).toString()
    }
    Column(
        modifier = if (labelShade) {
            Modifier
                .background(rgb(InkGold.INK_950).copy(alpha = WALLPAPER_LABEL_SHADE_ALPHA), RoundedCornerShape(16.dp))
                .padding(horizontal = 20.dp, vertical = 12.dp)
        } else {
            Modifier
        },
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text(
            text = timeText,
            color = rgb(InkGold.TEXT_STRONG),
            fontSize = clockSize,
            fontWeight = FontWeight.Light,
            lineHeight = clockSize,
            style = androidx.compose.ui.text.TextStyle(fontFeatureSettings = "tnum"),
        )
        Spacer(Modifier.height(10.dp))
        Text(
            text = dateText,
            color = rgb(InkGold.TEXT),
            fontSize = 15.sp,
            fontWeight = FontWeight.Medium,
        )
    }
}

@Composable
private fun SheetContent(
    apps: List<FlexApp>,
    favSet: Set<String>,
    query: String,
    searching: Boolean,
    selected: String?,
    touchOnly: Boolean,
    iconCache: FlexIconCache,
    onLaunch: (String) -> Unit,
    onToggleFavourite: (String) -> Unit,
    onColumnsChanged: (Int) -> Unit,
) {
    Surface(
        color = rgb(InkGold.INK_900),
        shape = RoundedCornerShape(18.dp),
        border = BorderStroke(1.dp, rgb(InkGold.INK_700)),
        modifier = Modifier
            .fillMaxSize()
            // Absorb clicks inside the sheet so they do not hit the dismiss scrim underneath.
            .clickable(
                interactionSource = remember { MutableInteractionSource() },
                indication = null,
            ) {},
    ) {
        Column(
            Modifier.fillMaxSize().padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(
                text = if (searching) "Results" else "All apps",
                color = rgb(InkGold.TEXT_MUTED),
                fontSize = 13.sp,
                fontWeight = FontWeight.SemiBold,
            )
            if (apps.isEmpty() && searching) {
                Column(
                    Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 40.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = "No app called \u201C${query.trim()}\u201D",
                        color = rgb(InkGold.TEXT_STRONG),
                        fontSize = 15.sp,
                        fontWeight = FontWeight.SemiBold,
                        textAlign = TextAlign.Center,
                    )
                    Text(
                        text = "Check the spelling, or clear the search.",
                        color = rgb(InkGold.TEXT_MUTED),
                        fontSize = 14.sp,
                        textAlign = TextAlign.Center,
                    )
                }
            } else {
                val gridState = rememberLazyGridState()
                val selectedIndex = remember(apps, selected) {
                    if (selected == null) -1 else apps.indexOfFirst { it.component == selected }
                }
                LaunchedEffect(selectedIndex) {
                    if (selectedIndex >= 0) {
                        val visible = gridState.layoutInfo.visibleItemsInfo.any { it.index == selectedIndex }
                        if (!visible) gridState.scrollToItem(selectedIndex)
                    }
                }
                BoxWithConstraints(Modifier.weight(1f).fillMaxWidth()) {
                    val cols = gridColumns(maxWidth, TileMinWidth, GridGap)
                    LaunchedEffect(cols) { onColumnsChanged(cols) }
                    LazyVerticalGrid(
                        columns = GridCells.Fixed(cols),
                        state = gridState,
                        contentPadding = PaddingValues(bottom = 16.dp),
                        horizontalArrangement = Arrangement.spacedBy(GridGap),
                        verticalArrangement = Arrangement.spacedBy(GridGap),
                        modifier = Modifier.fillMaxSize(),
                    ) {
                        items(apps, key = { it.component }) { app ->
                            AppTile(
                                app = app,
                                isFav = app.component in favSet,
                                isSelected = selected == app.component,
                                touchOnly = touchOnly,
                                iconCache = iconCache,
                                onOpen = { onLaunch(app.component) },
                                onToggleFav = { onToggleFavourite(app.component) },
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun AppTile(
    app: FlexApp,
    isFav: Boolean,
    isSelected: Boolean,
    touchOnly: Boolean,
    iconCache: FlexIconCache,
    onOpen: () -> Unit,
    onToggleFav: () -> Unit,
    labelShade: Boolean = false,
    bringSelectedIntoView: Boolean = false,
    modifier: Modifier = Modifier,
) {
    val tileInteraction = remember { MutableInteractionSource() }
    val openInteraction = remember { MutableInteractionSource() }
    val starInteraction = remember { MutableInteractionSource() }
    val tileHovered by tileInteraction.collectIsHoveredAsState()
    val openHovered by openInteraction.collectIsHoveredAsState()
    val openFocused by openInteraction.collectIsFocusedAsState()
    val openPressed by openInteraction.collectIsPressedAsState()
    val starHovered by starInteraction.collectIsHoveredAsState()
    val starFocused by starInteraction.collectIsFocusedAsState()
    val bringIntoViewRequester = remember { BringIntoViewRequester() }

    LaunchedEffect(isSelected, bringSelectedIntoView) {
        if (bringSelectedIntoView && isSelected) {
            bringIntoViewRequester.bringIntoView()
        }
    }

    val highlighted = isSelected || openHovered || openFocused
    val starVisible = touchOnly || tileHovered || openHovered || openFocused || starHovered || starFocused
    val iconScale by animateFloatAsState(
        targetValue = if (openPressed) 0.95f else 1f,
        animationSpec = tween(150, easing = FlexEase),
        label = "iconScale",
    )
    val density = LocalDensity.current
    val iconPx = remember(density) { with(density) { IconSize.roundToPx() } }
    val icon by produceState<ImageBitmap?>(initialValue = null, key1 = app.component, key2 = iconPx) {
        value = iconCache.load(app.component, iconPx)
    }

    Box(
        modifier
            .bringIntoViewRequester(bringIntoViewRequester)
            .hoverable(tileInteraction)
            .clip(RoundedCornerShape(14.dp)),
    ) {
        Column(
            Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(14.dp))
                .background(if (highlighted) rgb(InkGold.INK_800) else Color.Transparent)
                .flexFocusRing(openFocused, 14.dp)
                .hoverable(openInteraction)
                .clickable(
                    interactionSource = openInteraction,
                    indication = null,
                    role = Role.Button,
                    onClick = onOpen,
                )
                .padding(start = 4.dp, end = 4.dp, top = 12.dp, bottom = 10.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Box(
                Modifier
                    .size(IconSize)
                    .graphicsLayer { scaleX = iconScale; scaleY = iconScale }
                    .clip(RoundedCornerShape(15.dp))
                    .background(rgb(InkGold.INK_800)),
                contentAlignment = Alignment.Center,
            ) {
                val bmp = icon
                if (bmp != null) {
                    Image(
                        bitmap = bmp,
                        contentDescription = null,
                        contentScale = ContentScale.Crop,
                        modifier = Modifier.fillMaxSize(),
                    )
                }
            }
            Text(
                text = app.label,
                color = rgb(InkGold.TEXT),
                fontSize = 13.sp,
                lineHeight = 17.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                textAlign = TextAlign.Center,
                modifier = if (labelShade) {
                    Modifier
                        .background(
                            rgb(InkGold.INK_950).copy(alpha = WALLPAPER_LABEL_SHADE_ALPHA),
                            RoundedCornerShape(6.dp),
                        )
                        .padding(horizontal = 6.dp, vertical = 2.dp)
                } else {
                    Modifier.fillMaxWidth()
                },
            )
        }

        // Kept in composition and semantics tree so screen readers can always announce and toggle it.
        Box(
            Modifier
                .align(Alignment.TopEnd)
                .size(36.dp)
                .graphicsLayer { alpha = if (starVisible) 1f else 0f }
                .clip(RoundedCornerShape(10.dp))
                .background(
                    when {
                        starHovered -> rgb(InkGold.INK_700)
                        labelShade -> rgb(InkGold.INK_950).copy(alpha = 0.65f)
                        else -> Color.Transparent
                    },
                )
                .flexFocusRing(starFocused, 10.dp)
                .hoverable(starInteraction)
                .clickable(
                    interactionSource = starInteraction,
                    indication = null,
                    role = Role.Button,
                    onClick = onToggleFav,
                )
                .semantics {
                    contentDescription = if (isFav) {
                        "Remove ${app.label} from favourites"
                    } else {
                        "Add ${app.label} to favourites"
                    }
                },
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                painter = painterResource(if (isFav) R.drawable.ic_star_filled else R.drawable.ic_star),
                contentDescription = null,
                tint = rgb(if (isFav) InkGold.GOLD_400 else InkGold.TEXT_MUTED),
                modifier = Modifier.size(16.dp),
            )
        }
    }
}

@Composable
private fun AllAppsButton(narrow: Boolean, open: Boolean, onClick: () -> Unit) {
    val interactionSource = remember { MutableInteractionSource() }
    val focused by interactionSource.collectIsFocusedAsState()
    val shape = RoundedCornerShape(14.dp)
    val borderColor = if (focused || open) rgb(InkGold.GOLD_400) else rgb(InkGold.INK_700)
    val borderWidth = if (focused) 2.dp else 1.dp
    Row(
        Modifier
            .height(48.dp)
            .then(if (narrow) Modifier.width(48.dp) else Modifier)
            .clip(shape)
            .background(rgb(InkGold.INK_900))
            .border(borderWidth, borderColor, shape)
            .clickable(
                interactionSource = interactionSource,
                indication = null,
                role = Role.Button,
                onClick = onClick,
            )
            .semantics { contentDescription = "All apps" }
            .padding(horizontal = if (narrow) 0.dp else 16.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            painter = painterResource(R.drawable.ic_grid),
            contentDescription = null,
            tint = rgb(InkGold.TEXT_STRONG),
            modifier = Modifier.size(20.dp),
        )
        if (!narrow) {
            Text(
                text = "All apps",
                color = rgb(InkGold.TEXT_STRONG),
                fontSize = 15.sp,
                fontWeight = FontWeight.Medium,
                maxLines = 1,
            )
        }
    }
}

@Composable
private fun SearchBar(
    query: String,
    active: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val interactionSource = remember { MutableInteractionSource() }
    val focused by interactionSource.collectIsFocusedAsState()
    val shape = RoundedCornerShape(14.dp)
    val borderColor = if (focused || active) rgb(InkGold.GOLD_400) else rgb(InkGold.INK_700)
    val borderWidth = if (focused) 2.dp else 1.dp
    Row(
        modifier
            .height(48.dp)
            .clip(shape)
            .background(rgb(InkGold.INK_900).copy(alpha = 0.90f))
            .border(borderWidth, borderColor, shape)
            .clickable(
                interactionSource = interactionSource,
                indication = null,
                onClick = onClick,
            )
            .semantics {
                contentDescription = "Search apps"
                editableText = AnnotatedString(query)
            }
            .padding(horizontal = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(
            painter = painterResource(R.drawable.ic_search),
            contentDescription = null,
            tint = rgb(InkGold.TEXT_MUTED),
            modifier = Modifier.size(20.dp),
        )
        Text(
            text = query.ifEmpty { "Search apps" },
            color = rgb(if (query.isEmpty()) InkGold.TEXT_MUTED else InkGold.TEXT_STRONG),
            fontSize = 16.sp,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
    }
}

@Composable
private fun WallpaperButton(open: Boolean, onClick: () -> Unit) {
    val interactionSource = remember { MutableInteractionSource() }
    val focused by interactionSource.collectIsFocusedAsState()
    val shape = RoundedCornerShape(14.dp)
    val borderColor = if (focused || open) rgb(InkGold.GOLD_400) else rgb(InkGold.INK_700)
    val borderWidth = if (focused) 2.dp else 1.dp
    Box(
        Modifier
            .size(48.dp)
            .clip(shape)
            .background(rgb(InkGold.INK_900))
            .border(borderWidth, borderColor, shape)
            .clickable(
                interactionSource = interactionSource,
                indication = null,
                role = Role.Button,
                onClick = onClick,
            )
            .semantics { contentDescription = "Wallpaper settings" },
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            painter = painterResource(R.drawable.ic_settings),
            contentDescription = null,
            tint = rgb(InkGold.TEXT_STRONG),
            modifier = Modifier.size(20.dp),
        )
    }
}

@Composable
private fun WallpaperPanel(
    hasWallpaper: Boolean,
    dimPercent: Int,
    busy: Boolean,
    error: String?,
    onPick: () -> Unit,
    onDimChange: (Int) -> Unit,
    onDimCommit: () -> Unit,
    onReset: () -> Unit,
    onDismissError: () -> Unit,
    onClose: () -> Unit,
) {
    Surface(
        color = rgb(InkGold.INK_900),
        shape = RoundedCornerShape(18.dp),
        border = BorderStroke(1.dp, rgb(InkGold.INK_700)),
        modifier = Modifier
            .fillMaxWidth()
            .clickable(
                interactionSource = remember { MutableInteractionSource() },
                indication = null,
            ) {},
    ) {
        Column(
            Modifier.verticalScroll(rememberScrollState()).padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(
                Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = "Wallpaper",
                    color = rgb(InkGold.TEXT_STRONG),
                    fontSize = 15.sp,
                    fontWeight = FontWeight.SemiBold,
                )
                TextButton(onClick = onClose) {
                    Text("Close")
                }
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(onClick = onPick, enabled = !busy) {
                    Text(if (hasWallpaper) "Change picture" else "Choose picture")
                }
                if (hasWallpaper) {
                    OutlinedButton(onClick = onReset, enabled = !busy) {
                        Text("Back to default")
                    }
                }
            }
            if (hasWallpaper) {
                Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Row(
                        Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text("Dim", color = rgb(InkGold.TEXT), fontSize = 13.sp, fontWeight = FontWeight.Medium)
                        Text(
                            "$dimPercent%",
                            color = rgb(InkGold.TEXT),
                            style = TextStyle(fontSize = 13.sp, fontFeatureSettings = "tnum"),
                        )
                    }
                    Slider(
                        value = dimPercent.toFloat(),
                        onValueChange = { onDimChange(it.roundToInt()) },
                        onValueChangeFinished = onDimCommit,
                        valueRange = MIN_WALLPAPER_DIM.toFloat()..MAX_WALLPAPER_DIM.toFloat(),
                        modifier = Modifier.semantics { contentDescription = "Dim wallpaper" },
                    )
                }
            }
            if (busy) {
                Text(
                    "Saving picture\u2026",
                    color = rgb(InkGold.TEXT_MUTED),
                    fontSize = 12.sp,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
            if (error != null) {
                Text(
                    error,
                    color = rgb(InkGold.WARNING),
                    fontSize = 12.sp,
                    modifier = Modifier
                        .clickable(onClick = onDismissError)
                        .semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
            Text(
                "Kept on this phone only. Separate from your phone's wallpaper.",
                color = rgb(InkGold.TEXT_MUTED),
                fontSize = 12.sp,
            )
        }
    }
}
