package dev.anyleap.companion.platform

import android.app.Notification
import android.service.notification.StatusBarNotification
import androidx.core.app.NotificationCompat
import uniffi.anyleap_proto.ChatLineWire
import uniffi.anyleap_proto.NotifInput

/** What decides whether a notification action can take a typed reply. */
data class ActionShape(val contextual: Boolean, val freeForm: Boolean, val sendable: Boolean)

/** Suggestions the system adds are not the app's reply box. */
fun replyActionIndex(actions: List<ActionShape>): Int? =
    actions.indexOfFirst { !it.contextual && it.freeForm && it.sendable }.takeIf { it >= 0 }

/** The action behind both "can reply" and sending a reply. */
fun replyAction(notification: Notification): Notification.Action? {
    val actions = notification.actions ?: return null
    val shapes = actions.map { action ->
        ActionShape(
            contextual = action.isContextual,
            freeForm = action.remoteInputs?.any { it.allowFreeFormInput } == true,
            sendable = action.actionIntent != null,
        )
    }
    return replyActionIndex(shapes)?.let { actions[it] }
}

/** App names by package, including the ones this app is not allowed to see. Not thread-safe. */
class LabelCache(private val lookup: (String) -> String?) : (String) -> String? {
    private val labels = HashMap<String, String?>()

    override fun invoke(packageName: String): String? {
        if (packageName !in labels) labels[packageName] = lookup(packageName)
        return labels[packageName]
    }
}

fun extraText(value: CharSequence?): String = value?.toString().orEmpty()

/** A chat line without a person is the phone user's own. */
fun senderName(hasPerson: Boolean, personName: CharSequence?, userName: CharSequence?): String =
    if (hasPerson) extraText(personName) else extraText(userName).ifEmpty { "You" }

/**
 * Whether the phone user wrote a chat line. Some apps name the user on their own lines instead
 * of leaving the person out: keys decide when set, names only when neither has one.
 */
fun isOwnLine(
    personKey: String?,
    personName: CharSequence?,
    userKey: String?,
    userName: CharSequence?,
    hasPerson: Boolean,
): Boolean = when {
    !hasPerson -> true
    personKey != null || userKey != null -> personKey == userKey
    else -> extraText(personName).let { it.isNotEmpty() && it == extraText(userName) }
}

/** The raw fields of one notification. What is shown on a PC is decided in the Rust core. */
fun readNotification(sbn: StatusBarNotification, labelOf: (String) -> String?): NotifInput {
    val notification = sbn.notification
    val extras = notification.extras
    val style = NotificationCompat.MessagingStyle.extractMessagingStyleFromNotification(notification)
    return NotifInput(
        key = sbn.key,
        `package` = sbn.packageName,
        appLabel = labelOf(sbn.packageName),
        ongoing = notification.flags and Notification.FLAG_ONGOING_EVENT != 0,
        groupSummary = notification.flags and Notification.FLAG_GROUP_SUMMARY != 0,
        clearable = sbn.isClearable,
        canReply = replyAction(notification) != null,
        title = extraText(extras.getCharSequence(Notification.EXTRA_TITLE)),
        text = extraText(extras.getCharSequence(Notification.EXTRA_TEXT)),
        bigText = extraText(extras.getCharSequence(Notification.EXTRA_BIG_TEXT)),
        subText = extraText(extras.getCharSequence(Notification.EXTRA_SUB_TEXT)),
        template = extras.getString(Notification.EXTRA_TEMPLATE),
        category = notification.category,
        shortcut = notification.shortcutId,
        conversationTitle = style?.conversationTitle?.toString(),
        isGroup = style?.isGroupConversation == true,
        hasMessagingUser = style != null,
        // Oldest first, as the app added them. A nameless person: the Rust core names the chat.
        messages = style?.messages.orEmpty().map {
            val sender = senderName(it.person != null, it.person?.name, style?.user?.name)
            val fromMe = isOwnLine(
                it.person?.key, it.person?.name, style?.user?.key, style?.user?.name, it.person != null,
            )
            ChatLineWire(sender, extraText(it.text), it.timestamp, fromMe)
        },
        postedMs = sbn.postTime,
        // 0 when the app set none; the PC builds the history identity on it, like over adb.
        whenMs = notification.`when`,
    )
}
