package dev.anyleap.companion.data

/** What one PC is sent. */
data class Choices(val notifications: Boolean, val money: Boolean, val photos: Boolean)

/** What the question after pairing is pre-set to for a PC that was never asked. */
val NEW_PC_FORM = Choices(notifications = true, money = true, photos = false)

/**
 * A PC just paired: it is sent nothing and may manage nothing until the user answers. What a
 * [known] PC was sent before is kept only to pre-set the question.
 */
fun freshPairing(paired: PairedPc, known: PairedPc?): PairedPc = paired.copy(
    mayManage = false,
    mayPlaySound = false,
    mayHearSound = false,
    mayUseMic = false,
    mayControl = false,
    sendNotifications = false,
    sendMoney = false,
    sendPhotos = false,
    chosen = false,
    earlier = known?.let { if (it.chosen) it.choices() else it.earlier },
)

fun PairedPc.choices() = Choices(sendNotifications, sendMoney, sendPhotos)

/** What the question is pre-set to. May manage settings is always pre-set off, so it is not here. */
fun PairedPc.form(): Choices = earlier ?: NEW_PC_FORM

fun PairedPc.choosing(choices: Choices, mayManage: Boolean = this.mayManage): PairedPc = copy(
    sendNotifications = choices.notifications,
    sendMoney = choices.money,
    sendPhotos = choices.photos,
    mayManage = mayManage,
    chosen = true,
    earlier = null,
)
