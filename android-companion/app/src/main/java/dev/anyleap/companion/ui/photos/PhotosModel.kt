package dev.anyleap.companion.ui.photos

import android.net.Uri
import dev.anyleap.companion.data.Choice
import dev.anyleap.companion.data.MediaPerms
import dev.anyleap.companion.platform.MediaAccess
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch

/** The state of the Photos screen. The system's permissions are read again each time, never kept. */
class PhotosModel(private val access: MediaAccess) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val mutablePerms = MutableStateFlow(access.perms())
    private val mutableFailed = MutableStateFlow(0)

    val choice get() = access.choice
    val picked get() = access.picked
    val perms: StateFlow<MediaPerms> = mutablePerms

    /** How many picks the last "Add photos" could not keep. */
    val failed: StateFlow<Int> = mutableFailed

    /** The screen came back: the system's answer may have changed, and so may what the PCs see. */
    fun refresh() {
        access.refresh()
        mutablePerms.value = access.perms()
        scope.launch { access.announce() }
    }

    fun select(c: Choice) {
        access.setChoice(c)
        mutableFailed.value = 0
        scope.launch { access.announce() }
    }

    fun add(uris: List<Uri>) {
        if (uris.isEmpty()) return
        scope.launch {
            mutableFailed.value = access.addPicked(uris)
            access.announce()
        }
    }

    fun removeAll() {
        scope.launch {
            access.removeAll()
            mutableFailed.value = 0
            access.announce()
        }
    }
}
