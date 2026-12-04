package dev.anyleap.companion.data

import uniffi.anyleap_proto.LinkState
import uniffi.anyleap_proto.PcBeaconInfo

/**
 * Writes what a link state means for the stored PCs. Returns the name of a PC that has removed
 * this phone (it is deleted, which stops the retries), otherwise null.
 */
fun PairedPcStore.record(
    pcId: String,
    state: LinkState,
    previous: LinkState?,
    nowMs: Long,
    pending: PairedPcStore? = null,
): String? {
    val pc = list().find { it.pcId == pcId }
    if (pc == null) {
        // A removal of ours that has now reached the PC: nothing to announce.
        if (state is LinkState.Removed && pending?.list()?.any { it.pcId == pcId } == true) pending.remove(pcId)
        return null
    }
    if (state is LinkState.Removed) {
        remove(pcId)
        return pc.name
    }
    if (state is LinkState.Online || previous is LinkState.Online) upsert(pc.copy(lastSeenMs = nowMs))
    return null
}

/** Moves each paired PC to the address of a beacon with its id and certificate fingerprint. */
fun PairedPcStore.rediscovered(beacons: List<PcBeaconInfo>) {
    for (pc in list()) {
        val beacon = beacons.find { it.pcId == pc.pcId && it.fingerprint == pc.fingerprint } ?: continue
        val moved = pc.copy(hosts = listOf(beacon.host), port = beacon.port.toInt(), lastAddress = beacon.host)
        if (moved != pc) upsert(moved)
    }
}

/** The text of the ongoing notification. */
fun linkSummary(pcs: List<PairedPc>, states: Map<String, LinkState>): String {
    val online = pcs.filter { states[it.pcId] is LinkState.Online }
    return if (online.isEmpty()) "Waiting for your PCs" else "Connected to " + online.joinToString { it.name }
}
