package dev.anyleap.companion.data

/** Reconnect order: the last known address first, then every stored host. */
fun PairedPc.orderedHosts(): List<String> = (listOfNotNull(lastAddress) + hosts).distinct()
