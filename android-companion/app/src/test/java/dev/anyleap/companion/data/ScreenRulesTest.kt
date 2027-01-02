package dev.anyleap.companion.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.anyleap_proto.ScreenWant
import uniffi.anyleap_proto.TransferAnswer

class ScreenSizeTest {
    private val any: (Int, Int) -> Boolean = { _, _ -> true }

    @Test fun theLongerSideIsHeldToTheWishAndTheShapeStays() {
        assertEquals(720 to 1600, captureSize(1080, 2400, 1600, 2, any))
        assertEquals(1600 to 720, captureSize(2400, 1080, 1600, 2, any))
    }

    @Test fun aSmallerContentIsNotStretched() {
        assertEquals(600 to 1000, captureSize(600, 1000, 1600, 2, any))
    }

    @Test fun theSidesFollowTheEncodersAlignment() {
        assertEquals(720 to 1600, captureSize(1081, 2401, 1600, 2, any))
        assertEquals(656 to 1600, captureSize(1000, 2400, 1600, 16, any))
    }

    @Test fun aSizeTheEncoderRefusesIsTriedSmaller() {
        assertEquals(576 to 1280, captureSize(1080, 2400, 1600, 2) { w, h -> maxOf(w, h) <= 1280 })
        assertNull(captureSize(1080, 2400, 1600, 2) { _, _ -> false })
    }

    @Test fun aThinWindowKeepsAUsableSide() {
        assertEquals(128 to 1600, captureSize(50, 2400, 1600, 2, any))
    }
}

/** The one-second rule of SPEC-43 §4.2. */
class NudgeTest {
    @Test fun aKeyFrameSinceTheLastLookNeedsNothing() {
        assertEquals(Nudge.NONE, nudge(screenOn = true, outputs = 10, keys = 1))
    }

    @Test fun picturesWithoutAKeyFrameAskForOne() {
        assertEquals(Nudge.KEY_FRAME, nudge(screenOn = true, outputs = 10, keys = 0))
    }

    @Test fun noOutputAtAllDrawsOnceMore() {
        assertEquals(Nudge.REDRAW, nudge(screenOn = true, outputs = 0, keys = 0))
    }

    @Test fun aScreenThatIsOffIsLeftAlone() {
        assertEquals(Nudge.NONE, nudge(screenOn = false, outputs = 0, keys = 0))
        assertEquals(Nudge.NONE, nudge(screenOn = false, outputs = 3, keys = 0))
    }
}

/** What `ScreenControl` reads from the effects: whether a close pauses or ends the share. */
class ScreenSessionTest {
    private var now = 0L
    private val s = Session<ScreenWant> { now }
    private val want = ScreenWant(1600u, 60u, 8_000_000u)

    private fun ask(token: Int, request: ULong = 1u) = s.on(SessionEvent.Asked("a", request, want, token, true))

    private fun running() {
        ask(11)
        s.on(SessionEvent.Tapped("a", 11))
        s.on(SessionEvent.Opened(1))
    }

    @Test fun aBrokenStreamOnlyPauses() {
        running()
        assertTrue(pauses(s.on(SessionEvent.Broke(1))))
    }

    @Test fun theEndOfTheWaitEndsTheShare() {
        running()
        s.on(SessionEvent.Broke(1))
        assertFalse(pauses(s.on(SessionEvent.WaitOver(1))))
    }

    @Test fun aLateTimerEndsTheShareBeforeTheNewQuestion() {
        running()
        s.on(SessionEvent.Broke(1))
        now = SESSION_WAIT_MS
        val effects = ask(12, request = 2u)
        assertEquals(listOf(SessionEffect.Close, SessionEffect.Notify("a", 12)), effects)
        assertFalse(pauses(effects))
    }

    @Test fun stopEndsTheShare() {
        running()
        assertFalse(pauses(s.on(SessionEvent.Stop)))
    }

    private fun retried() = s.on(SessionEvent.Asked("a", 2u, want, 12, true, retry = true))
    private val refused = listOf(SessionEffect.Answer(2u, TransferAnswer.NotAllowed))

    /** The phone has not noticed the outage yet. */
    @Test fun stopWhileStillSharingRefusesTheRetryThatFollows() {
        running()
        s.on(SessionEvent.Stop)
        assertEquals(refused, retried())
    }

    /** Android's own Stop chip, before the phone noticed an outage. */
    @Test fun aShareAndroidEndedWhileSharingRefusesTheRetry() {
        running()
        s.on(SessionEvent.SystemStopped)
        assertEquals(refused, retried())
    }

    @Test fun aStartByTheUserAsksAfterAndroidEndedTheShare() {
        running()
        s.on(SessionEvent.SystemStopped)
        assertEquals(listOf(SessionEffect.Notify("a", 13)), ask(13, request = 3u))
    }

    @Test fun aShareAndroidEndedDuringTheWaitRefusesTheRetry() {
        running()
        s.on(SessionEvent.Broke(1))
        s.on(SessionEvent.SystemStopped)
        assertEquals(refused, retried())
    }

    @Test fun aStartByTheUserAsksAtOnceAfterAStop() {
        running()
        s.on(SessionEvent.Broke(1))
        s.on(SessionEvent.Stop)
        assertEquals(refused, retried())
        assertEquals(listOf(SessionEffect.Notify("a", 13)), ask(13, request = 3u))
    }
}
