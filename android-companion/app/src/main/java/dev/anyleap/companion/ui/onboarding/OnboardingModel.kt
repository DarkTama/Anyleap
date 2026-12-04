package dev.anyleap.companion.ui.onboarding

enum class Access { LocalNetwork, Notifications, NotificationAccess, Background }

data class PermissionRow(val access: Access, val granted: Boolean, val required: Boolean)

/** The rows this Android version needs; rows it does not need are left out. */
fun onboardingRows(sdk: Int, granted: Set<Access>): List<PermissionRow> = Access.entries
    .filter {
        when (it) {
            Access.LocalNetwork -> sdk >= 37
            Access.Notifications -> sdk >= 33
            else -> true
        }
    }
    .map { PermissionRow(it, it in granted, required = it != Access.Background) }

fun requiredLeft(rows: List<PermissionRow>): Int = rows.count { it.required && !it.granted }
