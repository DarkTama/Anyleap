package dev.anyleap.companion.ui.share

import dev.anyleap.companion.CompanionApp
import dev.anyleap.companion.data.ShareablePc
import dev.anyleap.companion.data.reachOf
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.combine

/** The paired PCs as the share screen and the tile see them: reachable, too old, or offline. */
fun pcRows(app: CompanionApp): Flow<List<ShareablePc>> =
    combine(app.pcStore.changes, app.link.states, app.link.transferable) { pcs, states, ready ->
        pcs.map { ShareablePc(it.pcId, it.name, reachOf(states[it.pcId], it.pcId in ready)) }
    }
