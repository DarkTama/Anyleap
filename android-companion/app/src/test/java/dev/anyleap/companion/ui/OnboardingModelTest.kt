package dev.anyleap.companion.ui

import dev.anyleap.companion.ui.onboarding.Access
import dev.anyleap.companion.ui.onboarding.Access.Background
import dev.anyleap.companion.ui.onboarding.Access.LocalNetwork
import dev.anyleap.companion.ui.onboarding.Access.NearbyDevices
import dev.anyleap.companion.ui.onboarding.Access.NotificationAccess
import dev.anyleap.companion.ui.onboarding.Access.Notifications
import dev.anyleap.companion.ui.onboarding.onboardingRows
import dev.anyleap.companion.ui.onboarding.requiredLeft
import org.junit.Assert.assertEquals
import org.junit.Test

class OnboardingModelTest {
    private fun shown(sdk: Int) = onboardingRows(sdk, emptySet()).map { it.access }
    private fun left(sdk: Int, vararg granted: Access) = requiredLeft(onboardingRows(sdk, granted.toSet()))

    @Test
    fun rows_follow_the_android_version() {
        assertEquals(listOf(NotificationAccess, Background), shown(29))
        assertEquals(listOf(NotificationAccess, Background, NearbyDevices), shown(31))
        assertEquals(listOf(Notifications, NotificationAccess, Background, NearbyDevices), shown(33))
        assertEquals(listOf(LocalNetwork, Notifications, NotificationAccess, Background, NearbyDevices), shown(37))
    }

    @Test
    fun continue_needs_every_required_row_and_not_the_background_one() {
        assertEquals(1, left(29))
        assertEquals(0, left(29, NotificationAccess))
        assertEquals(1, left(31))
        assertEquals(0, left(31, NotificationAccess))
        assertEquals(1, left(33, NotificationAccess))
        assertEquals(0, left(33, NotificationAccess, Notifications))
        assertEquals(1, left(37, NotificationAccess, Notifications, Background, NearbyDevices))
        assertEquals(0, left(37, NotificationAccess, Notifications, LocalNetwork))
    }
}
