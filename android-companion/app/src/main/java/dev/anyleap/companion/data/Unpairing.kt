package dev.anyleap.companion.data

/** A PC that was removed while unreachable is told for this long, then given up on. */
const val UNPAIR_KEPT_MS = 30L * 24 * 60 * 60 * 1000

/**
 * Forgets a PC the user unpaired. If it could not be [told], it is kept in [pending] so the link
 * can still tell it. In that store `pairedAtMs` is when the PC was removed.
 */
fun forget(paired: PairedPcStore, pending: PairedPcStore, pcId: String, told: Boolean, nowMs: Long) {
    val pc = paired.list().find { it.pcId == pcId } ?: return
    // Pending first: a crash in between must not lose the removal.
    if (!told) pending.upsert(pc.copy(pairedAtMs = nowMs))
    paired.remove(pcId)
}

fun PairedPcStore.expireUnpairs(nowMs: Long) {
    for (pc in list()) if (nowMs - pc.pairedAtMs >= UNPAIR_KEPT_MS) remove(pc.pcId)
}

/** The Home row of a removal that has not reached its PC yet. */
fun pendingRemovalText(name: String): String = "Removing $name — waiting for it to come online"
