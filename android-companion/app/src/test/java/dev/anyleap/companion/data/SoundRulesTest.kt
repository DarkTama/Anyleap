package dev.anyleap.companion.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.anyleap_proto.TransferAnswer

class SoundRulesTest {
    private var now = 0L
    private val session = SoundSession { now }

    @Test
    fun pcWithoutPermissionAsksOnceAndPersistsAfterAllow() {
        val effects = session.on(SoundEvent.Asked("pc1", 1u, token = 42, allowed = false, canAsk = true))
        assertEquals(listOf(SoundEffect.NotifyAsk("pc1", 42)), effects)
        assertEquals(SoundState.Asking("pc1", 1u, 42), session.state)

        val allowed = session.on(SoundEvent.Allowed("pc1", 42))
        assertEquals(
            listOf(
                SoundEffect.CancelAsk,
                SoundEffect.PersistAllowed("pc1"),
                SoundEffect.StartAudio("pc1", 1, 1u),
            ),
            allowed,
        )
        assertEquals(SoundState.Playing("pc1", 1, pausedByCall = false), session.state)
    }

    @Test
    fun pcWithoutPermissionDeclinedRefusesWithoutPersisting() {
        session.on(SoundEvent.Asked("pc1", 1u, token = 10, allowed = false, canAsk = true))
        val effects = session.on(SoundEvent.Declined("pc1", 10))
        assertEquals(
            listOf(SoundEffect.CancelAsk, SoundEffect.Answer(1u, TransferAnswer.NotAllowed)),
            effects,
        )
        assertEquals(SoundState.Idle, session.state)
    }

    @Test
    fun permittedPcStartsImmediatelyWithoutAsking() {
        val effects = session.on(SoundEvent.Asked("pc1", 1u, token = 11, allowed = true, canAsk = true))
        assertEquals(listOf(SoundEffect.StartAudio("pc1", 1, 1u)), effects)
        assertEquals(SoundState.Playing("pc1", 1, pausedByCall = false), session.state)
    }

    @Test
    fun secondPcGetsBusyWhileFirstIsAskingPlayingOrWaiting() {
        session.on(SoundEvent.Asked("pc1", 1u, token = 1, allowed = false, canAsk = true))
        assertEquals(
            listOf(SoundEffect.Answer(2u, TransferAnswer.Busy)),
            session.on(SoundEvent.Asked("pc2", 2u, token = 2, allowed = true, canAsk = true)),
        )

        session.on(SoundEvent.Allowed("pc1", 1))
        assertEquals(
            listOf(SoundEffect.Answer(3u, TransferAnswer.Busy)),
            session.on(SoundEvent.Asked("pc2", 3u, token = 3, allowed = true, canAsk = true)),
        )

        session.on(SoundEvent.Broke(1))
        assertEquals(
            listOf(SoundEffect.Answer(4u, TransferAnswer.Busy)),
            session.on(SoundEvent.Asked("pc2", 4u, token = 4, allowed = true, canAsk = true)),
        )
    }

    @Test
    fun stopRefusesSubsequentRetriesUntilManualStart() {
        session.on(SoundEvent.Asked("pc1", 1u, token = 1, allowed = true, canAsk = true))
        assertEquals(
            listOf(SoundEffect.StopAudio(holdLocksForWait = false)),
            session.on(SoundEvent.Stop),
        )
        assertEquals(SoundState.Idle, session.state)

        // Automatic retry from PC after Stop is refused.
        assertEquals(
            listOf(SoundEffect.Answer(2u, TransferAnswer.NotAllowed)),
            session.on(SoundEvent.Asked("pc1", 2u, token = 2, allowed = true, canAsk = true, retry = true)),
        )

        // Manual start by user (retry = false) clears refusal.
        assertEquals(
            listOf(SoundEffect.StartAudio("pc1", 2, 3u)),
            session.on(SoundEvent.Asked("pc1", 3u, token = 3, allowed = true, canAsk = true, retry = false)),
        )
    }

    @Test
    fun delayedFocusMarksPausedByCallUntilAudioFocusGain() {
        session.on(SoundEvent.Asked("pc1", 1u, token = 1, allowed = true, canAsk = true))
        assertEquals(
            listOf(SoundEffect.PauseAudio(paused = true)),
            session.on(SoundEvent.DelayedFocus(gen = 1)),
        )
        assertEquals(SoundState.Playing("pc1", 1, pausedByCall = true), session.state)

        // Stale DelayedFocus from an earlier session generation is ignored.
        assertEquals(emptyList<SoundEffect>(), session.on(SoundEvent.DelayedFocus(gen = 0)))

        assertEquals(
            listOf(SoundEffect.PauseAudio(paused = false)),
            session.on(SoundEvent.FocusChanged(FocusState.GAIN)),
        )
        assertEquals(SoundState.Playing("pc1", 1, pausedByCall = false), session.state)
    }

    @Test
    fun callPausesAndResumesWhilePermanentLossStopsSession() {
        session.on(SoundEvent.Asked("pc1", 1u, token = 1, allowed = true, canAsk = true))

        assertEquals(
            listOf(SoundEffect.PauseAudio(paused = true)),
            session.on(SoundEvent.FocusChanged(FocusState.LOSS_TRANSIENT)),
        )
        assertEquals(SoundState.Playing("pc1", 1, pausedByCall = true), session.state)

        assertEquals(
            listOf(SoundEffect.PauseAudio(paused = false)),
            session.on(SoundEvent.FocusChanged(FocusState.GAIN)),
        )
        assertEquals(SoundState.Playing("pc1", 1, pausedByCall = false), session.state)

        // Another app permanently taking audio focus ends playback and blocks auto-retries.
        assertEquals(
            listOf(SoundEffect.StopAudio(holdLocksForWait = false)),
            session.on(SoundEvent.FocusChanged(FocusState.LOSS)),
        )
        assertEquals(SoundState.Idle, session.state)
        assertEquals(
            listOf(SoundEffect.Answer(2u, TransferAnswer.NotAllowed)),
            session.on(SoundEvent.Asked("pc1", 2u, token = 2, allowed = true, canAsk = true, retry = true)),
        )
    }

    @Test
    fun wifiDropWaitsSixtySecondsAndResumesSamePcWithoutAsking() {
        session.on(SoundEvent.Asked("pc1", 1u, token = 1, allowed = true, canAsk = true))
        val broke = session.on(SoundEvent.Broke(1))
        assertEquals(
            listOf(SoundEffect.StopAudio(holdLocksForWait = true), SoundEffect.Wait(1, SOUND_WAIT_MS)),
            broke,
        )
        assertEquals(SoundState.Waiting("pc1", 1), session.state)

        now += 15_000
        assertEquals(
            listOf(SoundEffect.StartAudio("pc1", 2, 2u)),
            session.on(SoundEvent.Asked("pc1", 2u, token = 2, allowed = true, canAsk = true, retry = true)),
        )
        // Wait: if permission was revoked while disconnected, retry is refused.
        session.on(SoundEvent.PermissionRevoked("pc1"))
        assertEquals(SoundState.Idle, session.state)
        assertTrue(
            session.on(SoundEvent.Asked("pc1", 3u, token = 3, allowed = false, canAsk = true, retry = true))
                == listOf(SoundEffect.Answer(3u, TransferAnswer.NotAllowed)),
        )
    }

    @Test
    fun trackBufferStaysAShortRingAndStartThresholdFits() {
        // 40 ms ring: 48 kHz * 4 bytes/frame * 0.04 s = 7680 bytes.
        assertEquals(7680, soundTrackBufferBytes(1920))
        assertEquals(7680, soundTrackBufferBytes(3840))
        // A device whose minimum is larger keeps its minimum.
        assertEquals(15360, soundTrackBufferBytes(15360))
        // 20 ms threshold = 960 frames, capped to the buffer.
        assertEquals(960, soundTrackStartThresholdFrames(7680))
        assertEquals(960, soundTrackStartThresholdFrames(3840))
        assertEquals(480, soundTrackStartThresholdFrames(1920))
    }

    @Test
    fun waitExpiryReleasesLocksAndReturnsToIdle() {
        session.on(SoundEvent.Asked("pc1", 1u, token = 1, allowed = true, canAsk = true))
        session.on(SoundEvent.Broke(1))
        now += SOUND_WAIT_MS
        assertEquals(
            listOf(SoundEffect.StopAudio(holdLocksForWait = false)),
            session.on(SoundEvent.WaitOver(1)),
        )
        assertEquals(SoundState.Idle, session.state)
    }
}
