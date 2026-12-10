package dev.anyleap.companion.platform

import android.app.Notification
import android.app.RemoteInput
import android.content.Context
import android.content.Intent
import android.os.Bundle
import uniffi.anyleap_proto.ActionResult
import uniffi.anyleap_proto.notifFromInput

enum class ActionKind { DISMISS, REPLY }

/** Why a PC's request is refused, or null to go ahead. */
fun decide(active: Boolean, clearable: Boolean, hasReply: Boolean, kind: ActionKind): ActionResult? = when {
    !active -> ActionResult.GONE
    kind == ActionKind.DISMISS && !clearable -> ActionResult.NOT_ALLOWED
    kind == ActionKind.REPLY && !hasReply -> ActionResult.NOT_ALLOWED
    else -> null
}

fun dismiss(key: String): ActionResult = act(key, ActionKind.DISMISS) { listener, _ ->
    listener.cancelNotification(key)
}

/**
 * Fills the app's own reply box and sends its PendingIntent. The text goes only into the
 * results; the keys, and everything else about the Intent, come from the notification.
 */
fun reply(context: Context, key: String, text: String): ActionResult =
    act(key, ActionKind.REPLY) { _, action ->
        // `decide` has made sure there is one.
        val replyTo = action!!
        val inputs = replyTo.remoteInputs.filter { it.allowFreeFormInput }.toTypedArray()
        val results = Bundle().apply { inputs.forEach { putCharSequence(it.resultKey, text) } }
        val fillIn = Intent()
        RemoteInput.addResultsToIntent(inputs, fillIn, results)
        RemoteInput.setResultsSource(fillIn, RemoteInput.SOURCE_FREE_FORM_INPUT)
        replyTo.actionIntent.send(context, 0, fillIn)
    }

/** A PC can only act on what it was sent: not on this app's own notifications or filtered ones. */
private fun act(
    key: String,
    kind: ActionKind,
    run: (CompanionNotificationListener, Notification.Action?) -> Unit,
): ActionResult = runCatching {
    val listener = CompanionNotificationListener.instance ?: return ActionResult.FAILED
    val active = listener.activeNotifications ?: return ActionResult.FAILED
    val sbn = active.find {
        it.key == key && it.packageName != listener.packageName &&
            notifFromInput(readNotification(it) { null }) != null
    }
    val action = sbn?.let { replyAction(it.notification) }
    decide(sbn != null, sbn?.isClearable == true, action != null, kind)?.let { return it }
    run(listener, action)
    ActionResult.OK
}.getOrDefault(ActionResult.FAILED) // Includes a reply box the app has since cancelled.
