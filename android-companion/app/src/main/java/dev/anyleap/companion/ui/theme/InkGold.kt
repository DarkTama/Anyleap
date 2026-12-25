package dev.anyleap.companion.ui.theme

/**
 * Ink & Gold tokens as RGB. Source of truth: the `:root` block of `src/index.css`;
 * ThemeTokensTest fails when the two differ. Plain numbers so that test needs no Android classes.
 */
object InkGold {
    const val INK_950 = 0x12141FL
    const val INK_900 = 0x1B1E2EL
    const val INK_800 = 0x2A2D40L
    const val INK_700 = 0x3A3D52L
    const val TEXT_STRONG = 0xECEAE3L
    const val TEXT = 0xC9CBD6L
    const val TEXT_MUTED = 0x8B8FA3L
    const val GOLD_400 = 0xD8B46AL
    const val GOLD_600 = 0xA9822FL
    const val MIST_300 = 0xB7C9D6L
    const val SUCCESS = 0x6DB88BL
    const val SUCCESS_BG = 0x1B2C28L
    const val WARNING = 0xE0A858L
    const val WARNING_BG = 0x2A231DL
    const val DANGER = 0xE48282L
    const val DANGER_BG = 0x2B1A22L
    const val DANGER_SOLID = 0xB83D3DL

    val tokens: Map<String, Long> = mapOf(
        "ink-950" to INK_950, "ink-900" to INK_900, "ink-800" to INK_800, "ink-700" to INK_700,
        "text-strong" to TEXT_STRONG, "text" to TEXT, "text-muted" to TEXT_MUTED,
        "gold-400" to GOLD_400, "gold-600" to GOLD_600, "mist-300" to MIST_300,
        "status-success" to SUCCESS, "status-success-bg" to SUCCESS_BG,
        "status-warning" to WARNING, "status-warning-bg" to WARNING_BG,
        "status-danger" to DANGER, "status-danger-bg" to DANGER_BG,
        "status-danger-solid" to DANGER_SOLID,
    )
}
