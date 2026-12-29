package dev.anyleap.companion.data

import java.io.File
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject

data class PairedPc(
    val pcId: String,
    val name: String,
    val hosts: List<String>,
    val port: Int,
    val fingerprint: String,
    val lastAddress: String?,
    val pairedAtMs: Long,
    /** When the link to this PC was last up. */
    val lastSeenMs: Long? = null,
    /** This PC has reached the phone over wireless debugging, so it matters to it when that is off. */
    val usedWifiDebugging: Boolean = false,
    /** This PC may change settings on the phone. Off for a new pairing, whatever it was before. */
    val mayManage: Boolean = false,
    /** This PC may play its sound on this phone (SPEC-48). Off at first. */
    val mayPlaySound: Boolean = false,
    /** What this PC is sent. On for a PC from before the choice existed. */
    val sendNotifications: Boolean = true,
    val sendMoney: Boolean = true,
    val sendPhotos: Boolean = true,
    /** False until the user has answered what a newly paired PC receives. */
    val chosen: Boolean = true,
    /** What a PC paired again was sent before: only what the question is pre-set to. */
    val earlier: Choices? = null,
    /** This PC may see and control the screen through the phone helper without a question. */
    val mayControl: Boolean = false,
    /** This PC may receive this phone's sound alone through the helper (SPEC-50). Off at first. */
    val mayHearSound: Boolean = false,
    /** This PC may use this phone's microphone (SPEC-51). Off at first. */
    val mayUseMic: Boolean = false,
)

/** The paired PCs in `pcs.json`. One instance per file; an unreadable file counts as no PCs. */
class PairedPcStore(private val file: File) {
    private val state = MutableStateFlow(read())
    val changes: StateFlow<List<PairedPc>> = state

    fun list(): List<PairedPc> = state.value

    /** Adds the PC, or replaces the one with the same id in place. */
    @Synchronized
    fun upsert(pc: PairedPc) {
        val pcs = list()
        save(if (pcs.any { it.pcId == pc.pcId }) pcs.map { if (it.pcId == pc.pcId) pc else it } else pcs + pc)
    }

    @Synchronized
    fun remove(pcId: String) = save(list().filterNot { it.pcId == pcId })

    private fun save(pcs: List<PairedPc>) {
        val json = JSONArray(pcs.map { pc ->
            JSONObject()
                .put("pcId", pc.pcId)
                .put("name", pc.name)
                .put("hosts", JSONArray(pc.hosts))
                .put("port", pc.port)
                .put("fingerprint", pc.fingerprint)
                .put("lastAddress", pc.lastAddress)
                .put("pairedAtMs", pc.pairedAtMs)
                .put("lastSeenMs", pc.lastSeenMs)
                .put("usedWifiDebugging", pc.usedWifiDebugging)
                .put("mayManage", pc.mayManage)
                .put("mayPlaySound", pc.mayPlaySound)
                .put("mayControl", pc.mayControl)
                .put("mayHearSound", pc.mayHearSound)
                .put("mayUseMic", pc.mayUseMic)
                .put("sendNotifications", pc.sendNotifications)
                .put("sendMoney", pc.sendMoney)
                .put("sendPhotos", pc.sendPhotos)
                .put("chosen", pc.chosen)
                .put("earlier", pc.earlier?.let {
                    JSONObject().put("notifications", it.notifications).put("money", it.money).put("photos", it.photos)
                })
        })
        file.writeAtomically(json.toString().toByteArray())
        state.value = pcs
    }

    private fun read(): List<PairedPc> {
        if (!file.exists()) return emptyList()
        return try {
            val json = JSONArray(file.readText())
            List(json.length()) { i ->
                val o = json.getJSONObject(i)
                val hosts = o.getJSONArray("hosts")
                PairedPc(
                    pcId = o.getString("pcId"),
                    name = o.getString("name"),
                    hosts = List(hosts.length()) { hosts.getString(it) },
                    port = o.getInt("port"),
                    fingerprint = o.getString("fingerprint"),
                    lastAddress = if (o.has("lastAddress")) o.getString("lastAddress") else null,
                    pairedAtMs = o.getLong("pairedAtMs"),
                    lastSeenMs = if (o.has("lastSeenMs")) o.getLong("lastSeenMs") else null,
                    usedWifiDebugging = o.optBoolean("usedWifiDebugging"),
                    mayManage = o.optBoolean("mayManage"),
                    mayPlaySound = o.optBoolean("mayPlaySound", false),
                    // Missing in a file from before: off.
                    mayControl = o.optBoolean("mayControl"),
                    mayHearSound = o.optBoolean("mayHearSound"),
                    mayUseMic = o.optBoolean("mayUseMic", false),
                    // Missing in a file from before the choice existed: that PC is sent everything.
                    sendNotifications = o.optBoolean("sendNotifications", true),
                    sendMoney = o.optBoolean("sendMoney", true),
                    sendPhotos = o.optBoolean("sendPhotos", true),
                    chosen = o.optBoolean("chosen", true),
                    earlier = o.optJSONObject("earlier")?.let {
                        Choices(it.optBoolean("notifications"), it.optBoolean("money"), it.optBoolean("photos"))
                    },
                )
            }
        } catch (e: JSONException) {
            emptyList()
        }
    }
}
