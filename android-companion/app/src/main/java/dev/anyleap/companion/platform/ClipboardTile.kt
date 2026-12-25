package dev.anyleap.companion.platform

import android.app.PendingIntent
import android.content.Intent
import android.os.Build
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import dev.anyleap.companion.CompanionApp
import dev.anyleap.companion.data.Reach
import dev.anyleap.companion.data.ShareablePc
import dev.anyleap.companion.data.reachOf
import dev.anyleap.companion.data.soleReady
import dev.anyleap.companion.data.tileSubtitle
import dev.anyleap.companion.ui.share.ClipboardActivity

/** The Quick Settings tile "Clipboard to PC". It only opens [ClipboardActivity]; it reads nothing itself. */
class ClipboardTile : TileService() {
    private fun rows(): List<ShareablePc> {
        val app = application as CompanionApp
        val states = app.link.states.value
        val ready = app.link.transferable.value
        return app.pcStore.list().map { ShareablePc(it.pcId, it.name, reachOf(states[it.pcId], it.pcId in ready)) }
    }

    override fun onStartListening() {
        val tile = qsTile ?: return
        val pcs = rows()
        tile.state = if (pcs.any { it.reach == Reach.Ready }) Tile.STATE_ACTIVE else Tile.STATE_INACTIVE
        tile.subtitle = tileSubtitle(pcs)
        tile.updateTile()
    }

    override fun onClick() {
        val open = Intent(this, ClipboardActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val go = {
            if (Build.VERSION.SDK_INT >= 34) {
                // The Intent overload throws for apps targeting Android 14.
                startActivityAndCollapse(PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE))
            } else {
                @Suppress("DEPRECATION")
                startActivityAndCollapse(open)
            }
        }
        // A locked phone shows the unlock first and the sheet opens after it (the system starts the
        // pending intent behind the keyguard); nothing is read from the clipboard while it is locked.
        go()
    }
}
