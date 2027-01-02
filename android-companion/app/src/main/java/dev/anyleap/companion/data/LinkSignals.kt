package dev.anyleap.companion.data

import uniffi.anyleap_proto.AdbTransport
import uniffi.anyleap_proto.LinkState

/** What the online PCs currently say: latency, how they reach the phone over adb, who is watching. */
data class LinkSignals(
    val rttMs: Map<String, Int> = emptyMap(),
    val presence: Map<String, AdbTransport> = emptyMap(),
    val watching: Set<String> = emptySet(),
) {
    /** Some PC is showing the Overview, so it is worth repeating. */
    val anyWatching: Boolean get() = watching.isNotEmpty()

    fun rtt(pcId: String, ms: Int) = copy(rttMs = rttMs + (pcId to ms))

    fun presence(pcId: String, transport: AdbTransport?) =
        copy(presence = if (transport == null) presence - pcId else presence + (pcId to transport))

    fun watch(pcId: String, on: Boolean) = copy(watching = if (on) watching + pcId else watching - pcId)

    fun state(pcId: String, state: LinkState) =
        if (state is LinkState.Online) this else LinkSignals(rttMs - pcId, presence - pcId, watching - pcId)
}

enum class Latency { Good, Fair, Poor }

fun latencyBand(ms: Int): Latency = when {
    ms < 50 -> Latency.Good
    ms <= 150 -> Latency.Fair
    else -> Latency.Poor
}

val AdbTransport.debuggingName: String
    get() = if (this == AdbTransport.USB) "USB" else "Wireless"

/** The ongoing notification: who is connected, and which of them also uses debugging. */
fun linkText(
    pcs: List<PairedPc>,
    states: Map<String, LinkState>,
    presence: Map<String, AdbTransport>,
    unpairs: List<PairedPc> = emptyList(),
): String {
    if (pcs.isEmpty() && unpairs.isNotEmpty()) {
        return "Removing ${unpairs.joinToString { it.name }} when it comes online"
    }
    return linkSummary(pcs, states) + pcs.mapNotNull { pc ->
        presence[pc.pcId]?.let { " · ${pc.name} also over ${it.debuggingName} debugging" }
    }.joinToString("")
}

fun debuggingOffHint(
    pc: PairedPc,
    wifiEnabled: Boolean,
    presence: AdbTransport?,
    helperReady: Boolean = false,
): Boolean = !helperReady && pc.usedWifiDebugging && !wifiEnabled && presence != AdbTransport.USB
