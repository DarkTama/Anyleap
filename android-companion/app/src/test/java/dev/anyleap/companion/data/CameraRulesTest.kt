package dev.anyleap.companion.data

import dev.anyleap.companion.data.SessionEffect.Answer
import dev.anyleap.companion.data.SessionEffect.CancelAsk
import dev.anyleap.companion.data.SessionEffect.Close
import dev.anyleap.companion.data.SessionEffect.Notify
import dev.anyleap.companion.data.SessionEffect.Open
import dev.anyleap.companion.data.SessionEffect.Wait
import dev.anyleap.companion.data.SessionEvent.Asked
import dev.anyleap.companion.data.SessionEvent.Broke
import dev.anyleap.companion.data.SessionEvent.Declined
import dev.anyleap.companion.data.SessionEvent.Ended
import dev.anyleap.companion.data.SessionEvent.Gone
import dev.anyleap.companion.data.SessionEvent.Lost
import dev.anyleap.companion.data.SessionEvent.OpenFailed
import dev.anyleap.companion.data.SessionEvent.Opened
import dev.anyleap.companion.data.SessionEvent.Stop
import dev.anyleap.companion.data.SessionEvent.Tapped
import dev.anyleap.companion.data.SessionEvent.WaitOver
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import uniffi.anyleap_proto.CameraWant
import uniffi.anyleap_proto.TransferAnswer

private val want = CameraWant(null, "back", 1280u, 720u, 30u, 4_000_000u, false)
private val other = want.copy(torch = true)
private typealias Effect = SessionEffect<CameraWant>

class CameraSessionTest {
    private var now = 0L
    private val s = Session<CameraWant> { now }

    private fun asked(pc: String = "a", request: ULong = 1u, token: Int = 11, canAsk: Boolean = true, w: CameraWant = want, retry: Boolean = false) =
        s.on(Asked(pc, request, w, token, canAsk, retry))

    /** The PC asking again by itself. */
    private fun retried(pc: String = "a", request: ULong = 2u, token: Int = 12) = asked(pc, request, token, retry = true)

    private fun refused(request: ULong = 2u) = listOf(Answer(request, TransferAnswer.NotAllowed))

    /** Asked, tapped and streaming: generation 1. */
    private fun running() {
        asked()
        s.on(Tapped("a", 11))
        s.on(Opened(1))
    }

    private fun waiting() {
        running()
        s.on(Broke(1))
    }

    @Test fun anAskNotifiesAndOnlyTheTapOpens() {
        assertEquals(listOf(Notify("a", 11)), asked())
        assertEquals(SessionState.Asking("a", 1u, 11, want), s.state)
        assertEquals(listOf(CancelAsk, Open(1, want)), s.on(Tapped("a", 11)))
        assertEquals(SessionState.Running("a", 1, 1u), s.state)
        assertEquals(listOf(SessionEffect.Stream(1u)), s.on(Opened(1)))
        assertEquals(SessionState.Running("a", 1, null), s.state)
    }

    // A PC the user lets control the phone is not asked about (SPEC-45 §8).

    private fun allowed(pc: String = "a", request: ULong = 1u, canAsk: Boolean = true, retry: Boolean = false) =
        s.on(Asked(pc, request, want, 11, canAsk, retry, allowed = true))

    @Test fun anAllowedPcIsOpenedWithoutAQuestionAndASecondOneIsBusy() {
        assertEquals(listOf(Open(1, want)), allowed())
        assertEquals(listOf(Answer(2u, TransferAnswer.Busy)), allowed(pc = "b", request = 2u))
    }

    @Test fun anAllowedPcWhoseNoticeCannotBeShownIsRefused() {
        assertEquals(listOf(Answer(1u, TransferAnswer.NotAllowed)), allowed(canAsk = false))
        assertEquals(SessionState.Idle, s.state)
    }

    @Test fun afterStopItsOwnRetriesAreRefusedAndItsUsersNewRequestIsNot() {
        allowed()
        s.on(Opened(1))
        assertEquals(listOf(Close), s.on(Stop))
        assertEquals(listOf(Answer(2u, TransferAnswer.NotAllowed)), allowed(request = 2u, retry = true))
        assertEquals(listOf(Open(2, want)), allowed(request = 3u))
    }

    @Test fun aSessionBegunWithoutAQuestionDoesNotGoOnOnceThatIsOff() {
        allowed()
        s.on(Opened(1))
        s.on(Broke(1))
        // The switch went off and its Stop is not here yet: the retry comes first.
        assertEquals(listOf(Close, Answer(2u, TransferAnswer.NotAllowed)), retried())
        assertEquals(SessionState.Idle, s.state)
        assertEquals(refused(3u), allowed(request = 3u, retry = true))
        assertEquals(listOf(Notify("a", 11)), asked(request = 4u))
    }

    @Test fun aNewRequestOfAPcNoLongerAllowedIsAsked() {
        allowed()
        s.on(Opened(1))
        assertEquals(listOf(Close, Notify("a", 11)), asked(request = 2u))
    }

    // Each of these closes the source, on which the helper lifts all. Stop is also the permission
    // going off; Ended is the PC's own end, unpairing, and with null the link service ending.
    @Test fun everyEndOfAnAllowedSessionClosesItsSource() {
        allowed()
        s.on(Opened(1))
        assertEquals(listOf(Close), s.on(Stop))
        allowed()
        s.on(Opened(2))
        assertEquals(listOf(Close), s.on(Ended("a")))
        allowed()
        s.on(Opened(3))
        assertEquals(listOf(Close), s.on(Ended(null)))
        allowed()
        s.on(Opened(4))
        assertEquals(listOf(Close, Wait(4)), s.on(Broke(4)))
    }

    @Test fun aQuestionStillShownIsTakenDownWhenThePcIsAllowedMeanwhile() {
        asked()
        assertEquals(listOf(Answer(1u, TransferAnswer.Failed), CancelAsk, Open(1, want)), allowed(request = 2u))
    }

    @Test fun blockedNotificationsDecline() {
        assertEquals(listOf(Answer(1u, TransferAnswer.NotAllowed)), asked(canAsk = false))
        assertEquals(SessionState.Idle, s.state)
    }

    @Test fun declineAnswersAndEndsTheQuestion() {
        asked()
        assertEquals(listOf(CancelAsk, Answer(1u, TransferAnswer.NotAllowed)), s.on(Declined("a", 11)))
        assertEquals(SessionState.Idle, s.state)
    }

    @Test fun aStaleTapOrDeclineDoesNothing() {
        assertEquals(emptyList<Effect>(), s.on(Tapped("a", 11)))
        asked()
        assertEquals(emptyList<Effect>(), s.on(Tapped("a", 10)))
        assertEquals(emptyList<Effect>(), s.on(Tapped("b", 11)))
        assertEquals(emptyList<Effect>(), s.on(Declined("a", 10)))
        assertEquals(SessionState.Asking("a", 1u, 11, want), s.state)
        s.on(Tapped("a", 11))
        // The second tap.
        assertEquals(emptyList<Effect>(), s.on(Tapped("a", 11)))
        assertEquals(emptyList<Effect>(), s.on(Declined("a", 11)))
    }

    @Test fun thePcGivingUpTakesTheQuestionAway() {
        asked()
        assertEquals(emptyList<Effect>(), s.on(Gone(7u)))
        assertEquals(listOf(CancelAsk), s.on(Gone(1u)))
        assertEquals(SessionState.Idle, s.state)
        assertEquals(emptyList<Effect>(), s.on(Tapped("a", 11)))
    }

    @Test fun aSecondAskOfTheSamePcReplacesTheQuestion() {
        asked()
        assertEquals(listOf(Answer(1u, TransferAnswer.Failed), Notify("a", 12)), asked(request = 2u, token = 12))
        assertEquals(emptyList<Effect>(), s.on(Tapped("a", 11)))
        assertEquals(SessionState.Asking("a", 2u, 12, want), s.state)
    }

    @Test fun anotherPcIsBusyWhileAskingStreamingAndWaiting() {
        asked()
        val busy = listOf(Answer(9u, TransferAnswer.Busy))
        assertEquals(busy, asked(pc = "b", request = 9u))
        s.on(Tapped("a", 11))
        assertEquals(busy, asked(pc = "b", request = 9u))
        s.on(Opened(1))
        s.on(Broke(1))
        assertEquals(busy, asked(pc = "b", request = 9u))
        assertEquals(SessionState.Waiting("a", 1), s.state)
    }

    @Test fun theSamePcReplacesAStreamWithoutATap() {
        running()
        assertEquals(listOf(Open(2, other)), asked(request = 2u, w = other, canAsk = false))
        assertEquals(SessionState.Running("a", 2, 2u, until = SESSION_WAIT_MS), s.state)
        // Again before the camera is open: the older request is let go.
        assertEquals(listOf(Answer(2u, TransferAnswer.Failed), Open(3, want)), asked(request = 3u))
        // What the replaced camera still reports changes nothing.
        assertEquals(emptyList<Effect>(), s.on(Opened(2)))
        assertEquals(emptyList<Effect>(), s.on(Broke(2)))
        assertEquals(emptyList<Effect>(), s.on(Lost(1)))
    }

    @Test fun aBrokenStreamWaitsForThePcWhichComesBackWithoutATap() {
        running()
        assertEquals(listOf(Close, Wait(1)), s.on(Broke(1)))
        assertEquals(SessionState.Waiting("a", 1), s.state)
        assertEquals(listOf(Open(2, want)), asked(request = 2u))
        // The old wait ends nothing.
        assertEquals(emptyList<Effect>(), s.on(WaitOver(1)))
        assertEquals(SessionState.Running("a", 2, 2u, until = SESSION_WAIT_MS), s.state)
    }

    @Test fun theWaitEndsTheSessionAndTheNextAskNeedsATap() {
        waiting()
        assertEquals(listOf(Close), s.on(WaitOver(1)))
        assertEquals(SessionState.Idle, s.state)
        assertEquals(listOf(Notify("a", 12)), asked(request = 2u, token = 12))
    }

    @Test fun thePcGivingUpWhileTheCameraOpensWaits() {
        asked()
        s.on(Tapped("a", 11))
        assertEquals(listOf(Close, Wait(1)), s.on(Gone(1u)))
        assertEquals(SessionState.Waiting("a", 1), s.state)
    }

    @Test fun aCameraThatDoesNotOpenIsRefused() {
        asked()
        s.on(Tapped("a", 11))
        assertEquals(listOf(Answer(1u, TransferAnswer.Busy), Close), s.on(OpenFailed(1, inUse = true)))
        assertEquals(SessionState.Idle, s.state)
        asked(request = 2u, token = 12)
        s.on(Tapped("a", 12))
        assertEquals(listOf(Answer(2u, TransferAnswer.Failed), Close), s.on(OpenFailed(2, inUse = false)))
    }

    @Test fun aCameraTakenFromAStreamIsWaitedForLikeABrokenStream() {
        running()
        assertEquals(listOf(Close, Wait(1)), s.on(Lost(1)))
        assertEquals(SessionState.Waiting("a", 1), s.state)
        // The PC comes back without a tap.
        assertEquals(listOf(Open(2, want)), asked(request = 2u))
        s.on(Opened(2))
        assertEquals(listOf(Close, Wait(2)), s.on(Lost(2)))
    }

    @Test fun aCameraReportedInUseDuringAStreamIsTakenToo() {
        running()
        assertEquals(listOf(Close, Wait(1)), s.on(OpenFailed(1, inUse = true)))
    }

    @Test fun aRetryThatFindsTheCameraInUseIsBusyAndTheWaitRunsOn() {
        running()
        s.on(Lost(1))
        now = 20_000
        asked(request = 2u)
        assertEquals(listOf(Answer(2u, TransferAnswer.Busy), Close, Wait(2, 40_000)), s.on(Lost(2)))
        assertEquals(SessionState.Waiting("a", 2), s.state)
        now = 50_000
        asked(request = 3u)
        assertEquals(
            listOf(Answer(3u, TransferAnswer.Busy), Close, Wait(3, 10_000)),
            s.on(OpenFailed(3, inUse = true)),
        )
        assertEquals(listOf(Close), s.on(WaitOver(3)))
        assertEquals(listOf(Notify("a", 12)), asked(request = 4u, token = 12))
    }

    /** The retry of a lost link may find the camera in use too. */
    @Test fun aRetryAfterABrokenStreamThatFindsTheCameraInUseWaitsOn() {
        waiting()
        now = 5_000
        asked(request = 2u)
        assertEquals(listOf(Answer(2u, TransferAnswer.Busy), Close, Wait(2, 55_000)), s.on(Lost(2)))
    }

    @Test fun aRetryFindingTheCameraInUseAfterTheWaitEndsTheSession() {
        running()
        s.on(Lost(1))
        now = 59_000
        asked(request = 2u)
        now = SESSION_WAIT_MS
        assertEquals(listOf(Answer(2u, TransferAnswer.Busy), Close), s.on(Lost(2)))
        assertEquals(SessionState.Idle, s.state)
    }

    /** A lens or torch change that finds the camera in use: still no new tap. */
    @Test fun aReplacementThatFindsTheCameraInUseIsWaitedFor() {
        running()
        now = 1_000
        asked(request = 2u, w = other)
        assertEquals(
            listOf(Answer(2u, TransferAnswer.Busy), Close, Wait(2)),
            s.on(OpenFailed(2, inUse = true)),
        )
    }

    @Test fun aCameraTakenBeforeTheFirstStreamIsBusyAndTheEnd() {
        asked()
        s.on(Tapped("a", 11))
        assertEquals(listOf(Answer(1u, TransferAnswer.Busy), Close), s.on(Lost(1)))
        assertEquals(SessionState.Idle, s.state)
    }

    @Test fun anotherPcIsBusyWhileTheCameraIsWaitedFor() {
        running()
        s.on(Lost(1))
        assertEquals(listOf(Answer(9u, TransferAnswer.Busy)), asked(pc = "b", request = 9u))
    }

    @Test fun stopWhileTheCameraIsWaitedForRefusesThePcsRetries() {
        running()
        s.on(Lost(1))
        assertEquals(listOf(Close), s.on(Stop))
        assertEquals(SessionState.Idle, s.state)
        assertEquals(refused(), retried())
        // Every one of them, however late.
        now = SESSION_WAIT_MS * 2
        assertEquals(refused(3u), retried(request = 3u))
    }

    @Test fun aStartByTheUserAsksAtOnceAndEndsTheRefusal() {
        waiting()
        s.on(Stop)
        assertEquals(listOf(Notify("a", 12)), asked(request = 2u, token = 12))
        s.on(Declined("a", 12))
        assertEquals(listOf(Notify("a", 13)), retried(request = 3u, token = 13))
    }

    /** The phone has not noticed the outage yet. */
    @Test fun stopWhileStillStreamingRefusesTheRetryThatFollows() {
        running()
        assertEquals(listOf(Close), s.on(Stop))
        assertEquals(refused(), retried())
    }

    @Test fun stopWhileARetryOpensRefusesTheNextOne() {
        waiting()
        retried()
        assertEquals(listOf(Answer(2u, TransferAnswer.NotAllowed), Close), s.on(Stop))
        assertEquals(refused(3u), retried(request = 3u))
    }

    @Test fun stopDuringABrokenStreamRefusesThePcsRetry() {
        waiting()
        assertEquals(listOf(Close), s.on(Stop))
        assertEquals(refused(), retried())
    }

    private fun takenAndStopped() {
        running()
        s.on(Lost(1))
        s.on(Stop)
    }

    @Test fun theRefusalAfterStopIsNotForAnotherPc() {
        takenAndStopped()
        assertEquals(listOf(Notify("b", 12)), retried(pc = "b"))
    }

    @Test fun stoppingAnotherPcKeepsTheFirstRefused() {
        takenAndStopped()
        asked(pc = "b", request = 3u, token = 13)
        s.on(Tapped("b", 13))
        s.on(Stop)
        assertEquals(refused(4u), retried(request = 4u))
    }

    @Test fun theRefusalAfterStopEndsWithThePcsOwnStop() {
        takenAndStopped()
        s.on(Ended("a"))
        assertEquals(listOf(Notify("a", 12)), retried())
    }

    /** The service ending here is not the PC saying its session ended. */
    @Test fun theRefusalAfterStopOutlivesTheService() {
        takenAndStopped()
        s.on(Ended(null))
        assertEquals(refused(), retried())
    }

    @Test fun anEndThatIsNotAStopRefusesNothing() {
        running()
        s.on(Ended(null))
        assertEquals(listOf(Notify("a", 12)), retried())
    }

    @Test fun unpairingEndsAWaitForTheCamera() {
        running()
        s.on(Lost(1))
        assertEquals(listOf(Close), s.on(Ended("a")))
        assertEquals(SessionState.Idle, s.state)
    }

    @Test fun stopEndsStreamingWaitingAndOpeningButNotAQuestion() {
        asked()
        assertEquals(emptyList<Effect>(), s.on(Stop))
        s.on(Tapped("a", 11))
        assertEquals(listOf(Answer(1u, TransferAnswer.NotAllowed), Close), s.on(Stop))
        assertEquals(SessionState.Idle, s.state)
    }

    /** The timer behind [WaitOver] stands still while the phone sleeps. */
    @Test fun afterTheWaitAnAskNeedsATapAlsoWhenTheTimerIsLate() {
        waiting()
        now = SESSION_WAIT_MS - 1
        assertEquals(listOf(Open(2, want)), asked(request = 2u, token = 12))
        s.on(Opened(2))
        s.on(Broke(2))
        now += SESSION_WAIT_MS
        assertEquals(listOf(Close, Notify("a", 13)), asked(request = 3u, token = 13))
        assertEquals(SessionState.Asking("a", 3u, 13, want), s.state)
        assertEquals(emptyList<Effect>(), s.on(WaitOver(2)))
    }

    @Test fun afterTheWaitAnotherPcMayAskAlsoWhenTheTimerIsLate() {
        waiting()
        now = SESSION_WAIT_MS
        assertEquals(listOf(Close, Notify("b", 12)), asked(pc = "b", request = 2u, token = 12))
    }

    @Test fun stopWhileWaiting() {
        waiting()
        assertEquals(listOf(Close), s.on(Stop))
        assertEquals(SessionState.Idle, s.state)
    }

    @Test fun theEndOfAnotherPcChangesNothing() {
        running()
        assertEquals(emptyList<Effect>(), s.on(Ended("b")))
        assertEquals(SessionState.Running("a", 1, null), s.state)
    }

    @Test fun theEndOfTheSessionsPcEndsIt() {
        running()
        assertEquals(listOf(Close), s.on(Ended("a")))
        assertEquals(SessionState.Idle, s.state)
    }

    @Test fun theLinkEndingEndsAQuestionToo() {
        asked()
        assertEquals(listOf(CancelAsk, Answer(1u, TransferAnswer.Failed)), s.on(Ended(null)))
        assertEquals(SessionState.Idle, s.state)
        assertEquals(emptyList<Effect>(), s.on(Ended(null)))
    }
}

class CameraChoiceTest {
    private val back = Lens("0", "back", listOf(1920 to 1080, 1280 to 720, 640 to 480), listOf(15..15, 15..30, 30..30, 60..60), true)
    private val front = Lens("1", "front", listOf(640 to 480), listOf(7..30), false)

    @Test fun theLensByIdElseByFacingElseTheBackOne() {
        val lenses = listOf(front, back)
        assertEquals(front, chooseLens(lenses, "1", "back"))
        assertEquals(front, chooseLens(lenses, "9", "front"))
        assertEquals(back, chooseLens(lenses, null, ""))
        assertEquals(back, chooseLens(lenses, "9", "external"))
        assertEquals(front, chooseLens(listOf(front), null, "back"))
        assertNull(chooseLens(emptyList(), null, "back"))
    }

    @Test fun theNearestSize() {
        assertEquals(1280 to 720, chooseSize(back.sizes, 1280, 720))
        assertEquals(1920 to 1080, chooseSize(back.sizes, 1434, 1080))
        assertEquals(640 to 480, chooseSize(back.sizes, 160, 120))
        assertNull(chooseSize(emptyList(), 1280, 720))
    }

    @Test fun onlySizesWithinTheLimits() {
        assertEquals(
            listOf(1920 to 1080, 160 to 120),
            usableSizes(listOf(4000 to 3000, 1920 to 1440, 1920 to 1080, 177 to 144, 160 to 120, 128 to 96)),
        )
    }

    @Test fun theNearestRateAsFixedAsItComes() {
        assertEquals(30..30, chooseFps(back.fps, 30))
        assertEquals(60..60, chooseFps(back.fps, 50))
        assertEquals(15..15, chooseFps(back.fps, 1))
        assertEquals(7..30, chooseFps(front.fps, 60))
        assertNull(chooseFps(emptyList(), 30))
        assertEquals(listOf(15, 30, 60), rates(back.fps + listOf(120..120)))
    }

    private fun listed(
        id: String,
        facing: String = "back",
        minZoom: Float? = null,
        torch: Boolean = true,
        focal: Float? = null,
        sensorWidth: Float? = null,
    ) = ListedCamera(
        id = id,
        facing = facing,
        sizes = listOf(1920 to 1080, 1280 to 720),
        fps = listOf(15..30, 30..30),
        torch = torch,
        minZoom = minZoom,
        focal = focal,
        sensorWidth = sensorWidth,
    )

    private val hd = 1280 to 720
    private val fullHd = 1920 to 1080

    private fun fast(
        highSpeed: Map<Pair<Int, Int>, List<IntRange>>,
        normal: List<IntRange> = listOf(15..30, 30..30),
        minZoom: Float? = null,
    ) = expandLenses(listOf(listed("0", minZoom = minZoom).copy(fps = normal, highSpeed = highSpeed)), sdkInt = 34)

    @Test fun highSpeedOnlyForTheSizesThatReachSixtyAndTheFixedRange() {
        val lens = fast(mapOf(hd to listOf(30..60, 60..60, 120..120), fullHd to listOf(120..120)))[0]
        assertEquals(mapOf(hd to 60..60), lens.highSpeed)
        assertEquals(Recording(hd, 60..60, highSpeed = true), recording(lens, lens.sizes, 1280, 720, 60))
        assertEquals(Recording(hd, 30..30, highSpeed = false), recording(lens, lens.sizes, 1280, 720, 30))
        assertEquals(Recording(fullHd, 30..30, highSpeed = false), recording(lens, lens.sizes, 1920, 1080, 60))
        // The encoder's sizes decide the size; nothing is left without one.
        assertNull(recording(lens, emptyList(), 1280, 720, 60))
    }

    @Test fun highSpeedOnlyAtOneHundredTwentyIsNoSixty() {
        val lens = fast(mapOf(hd to listOf(30..120, 120..120)))[0]
        assertEquals(emptyMap<Pair<Int, Int>, IntRange>(), lens.highSpeed)
        assertEquals(Recording(hd, 30..30, highSpeed = false), recording(lens, lens.sizes, 1280, 720, 60))
    }

    @Test fun noHighSpeedWhereTheNormalRangesReachSixty() {
        val lens = fast(mapOf(hd to listOf(60..60)), normal = listOf(30..30, 60..60))[0]
        assertEquals(emptyMap<Pair<Int, Int>, IntRange>(), lens.highSpeed)
        assertEquals(Recording(hd, 60..60, highSpeed = false), recording(lens, lens.sizes, 1280, 720, 60))
    }

    @Test fun noHighSpeedTogetherWithTheUltrawideEntry() {
        val (main, wide) = fast(mapOf(hd to listOf(60..60)), minZoom = 0.6f)
        assertEquals(mapOf(hd to 60..60), main.highSpeed)
        assertEquals(emptyMap<Pair<Int, Int>, IntRange>(), wide.highSpeed)
        assertEquals(Recording(hd, 30..30, highSpeed = false), recording(wide, wide.sizes, 1280, 720, 60))
    }

    @Test fun aRefusedSessionFallsBackToThirtyOnceAndNotInALoop() {
        val lens = fast(mapOf(hd to listOf(60..60)))[0]
        val first = recording(lens, lens.sizes, 1280, 720, 60)!!
        val second = afterRefusal(first, lens)!!
        assertEquals(Recording(hd, 30..30, highSpeed = false), second)
        assertNull(afterRefusal(second, lens))
    }

    @Test fun ultrawideEntriesForHalfPointSixOneAndNone() {
        val half = expandLenses(listOf(listed("0", minZoom = 0.5f)), sdkInt = 30)
        assertEquals(listOf("0", "0@0.5"), half.map { it.id })
        assertEquals(listOf(null, 0.5f), half.map { it.zoom })
        assertEquals(listOf("0", "0"), half.map { it.cameraId })

        val six = expandLenses(listOf(listed("0", minZoom = 0.6f)), sdkInt = 34)
        assertEquals(listOf("0", "0@0.6"), six.map { it.id })
        assertEquals(listOf(null, 0.6f), six.map { it.zoom })
        assertEquals(listOf("0", "0"), six.map { it.cameraId })

        val one = expandLenses(listOf(listed("0", minZoom = 1.0f)), sdkInt = 34)
        assertEquals(listOf("0"), one.map { it.id })

        val none = expandLenses(listOf(listed("0", minZoom = null)), sdkInt = 34)
        assertEquals(listOf("0"), none.map { it.id })
    }

    @Test fun androidTenGetsNoUltrawideEntry() {
        val got = expandLenses(listOf(listed("0", minZoom = 0.6f)), sdkInt = 29)
        assertEquals(listOf("0"), got.map { it.id })
        assertEquals(listOf(null), got.map { it.zoom })
    }

    @Test fun noSecondEntryWhenTheUltrawideIsAlreadyListed() {
        val main = listed("0", minZoom = 0.6f, focal = 4.7f, sensorWidth = 6.4f)
        val wide = listed("2", minZoom = 1.0f, focal = 2.2f, sensorWidth = 4.71f)
        val got = expandLenses(listOf(main, wide), sdkInt = 34)
        assertEquals(listOf("0", "2"), got.map { it.id })

        // A listed telephoto is narrower, not the ultrawide: 0.6x is still added.
        val tele = listed("3", minZoom = 1.0f, focal = 10.0f, sensorWidth = 4.8f)
        val withTele = expandLenses(listOf(main, tele), sdkInt = 34)
        assertEquals(listOf("0", "0@0.6", "3"), withTele.map { it.id })
    }

    @Test fun idsThatContainTheSeparatorStillResolveCleanly() {
        val lenses = expandLenses(
            listOf(
                listed("cam@0", minZoom = 0.6f),
                listed("1@0.6", facing = "front", minZoom = 1.0f, torch = false),
                listed("0", facing = "external", minZoom = 0.6f),
                listed("0@0.6", facing = "external", minZoom = 1.0f),
            ),
            sdkInt = 34,
        )
        val normal = chooseLens(lenses, "cam@0", "back")!!
        assertEquals("cam@0", normal.cameraId)
        assertNull(normal.zoom)

        val wide = chooseLens(lenses, "cam@0@0.6", "back")!!
        assertEquals("cam@0", wide.cameraId)
        assertEquals(0.6f, wide.zoom)

        // A real camera whose own id looks like a synthetic id opens itself at normal zoom.
        val literal = chooseLens(lenses, "1@0.6", "front")!!
        assertEquals("1@0.6", literal.cameraId)
        assertNull(literal.zoom)

        // A real camera keeps its id: the entry that would take it is not offered.
        val extIds = lenses.filter { it.facing == "external" }.map { it.id }
        assertEquals(listOf("0", "0@0.6"), extIds)
        val realExt = chooseLens(lenses, "0@0.6", "external")!!
        assertEquals("0@0.6", realExt.cameraId)
        assertNull(realExt.zoom)
    }

    @Test fun madeUpOrStaleIdsNeverOpenUnlistedCamerasOrInventZoom() {
        val lenses = expandLenses(
            listOf(
                listed("0", facing = "back", minZoom = 0.6f),
                listed("1", facing = "front", minZoom = 1.0f, torch = false),
            ),
            sdkInt = 34,
        )
        // "2" is the hidden physical ultrawide id; "0@0.5" is stale from another phone; "0@0.2" is made up.
        for (bad in listOf("2", "2@0.6", "0@0.5", "0@0.2", "99", "0@abc", "@0.6")) {
            val chosen = chooseLens(lenses, bad, "back")!!
            assertEquals(bad, "0", chosen.cameraId)
            assertNull(bad, chosen.zoom)
        }
        val staleFront = chooseLens(lenses, "9@0.5", "front")!!
        assertEquals("1", staleFront.cameraId)
        assertNull(staleFront.zoom)
    }
}

class UnlistedLensTest {
    @Test fun theIdsZeroToNineThatAreNotListed() {
        assertEquals(listOf("2", "3", "4", "5", "6", "7", "8", "9"), unlistedIds(listOf("0", "1", "41")))
    }

    @Test fun oneLinePerId() {
        assertEquals(
            "unlisted lens id=2 readable=yes facing=back minZoom=0.6 focal=2.2 sensorWidth=4.71",
            unlistedLine("2", UnlistedLens("back", 0.6f, listOf(2.2f), 4.71f)),
        )
        assertEquals(
            "unlisted lens id=5 readable=yes facing=front minZoom=- focal=- sensorWidth=-",
            unlistedLine("5", UnlistedLens("front", null, emptyList(), null)),
        )
        assertEquals("unlisted lens id=3 readable=no", unlistedLine("3", null))
    }
}
