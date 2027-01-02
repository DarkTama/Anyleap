package dev.anyleap.companion.data

import dev.anyleap.companion.platform.MIC_CHUNK_FRAMES
import dev.anyleap.companion.platform.MIC_SAMPLE_RATE
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.anyleap_proto.TransferAnswer

private inline fun <reified T> assertIs(value: Any?): T {
    assertTrue("Expected ${T::class.simpleName}, got $value", value is T)
    return value as T
}

class MicRulesTest {
    private class Rig {
        var now = 0L
        val session = MicSession { now }

        fun on(event: MicEvent): List<MicEffect> = session.on(event)

        fun ask(
            pc: String = "a",
            req: ULong = 10u,
            allowed: Boolean = false,
            canAsk: Boolean = true,
            retry: Boolean = false,
        ) = on(MicEvent.Asked(pc, req, allowed, canAsk, retry))

        fun allow(pc: String = "a", token: Int) = on(MicEvent.Allowed(pc, token))
    }

    private fun List<MicEffect>.start(): MicEffect.Start = filterIsInstance<MicEffect.Start>().single()
    private fun List<MicEffect>.answer(): MicEffect.Answer = filterIsInstance<MicEffect.Answer>().single()
    private fun List<MicEffect>.ask(): MicEffect.Ask = filterIsInstance<MicEffect.Ask>().single()
    private fun List<MicEffect>.has(effect: MicEffect): Boolean = contains(effect)

    @Test
    fun right_off_asks_once_per_start_and_allow_persists_and_starts() {
        val rig = Rig()
        val first = rig.ask()
        val ask = first.ask()
        assertFalse(ask.rightOn)
        assertIs<MicState.Asking>(rig.session.state)

        val allowed = rig.allow(token = ask.token)
        assertTrue(allowed.has(MicEffect.CancelAsk))
        assertTrue(allowed.has(MicEffect.PersistAllowed("a")))
        val start = allowed.start()
        assertEquals(10uL, start.request)
        assertIs<MicState.Starting>(rig.session.state)

        // A wrong token changes nothing.
        assertEquals(emptyList<MicEffect>(), rig.allow(token = ask.token + 99))

        val opened = rig.on(MicEvent.Opened(start.gen))
        assertEquals(listOf(MicEffect.Stream(10u)), opened)
        assertIs<MicState.Live>(rig.session.state)

        // The next start asks again while the right is off.
        rig.on(MicEvent.Ended("a"))
        val again = rig.ask(req = 11u)
        assertFalse(again.ask().rightOn)
    }

    @Test
    fun right_on_starts_without_a_question() {
        val rig = Rig()
        val started = rig.ask(req = 20u, allowed = true)
        assertEquals(20uL, started.start().request)
        assertTrue(started.none { it is MicEffect.Ask })
        val state = assertIs<MicState.Starting>(rig.session.state)
        assertFalse(state.fromTap)
    }

    @Test
    fun decline_and_blocked_notifications_answer_not_allowed() {
        val rig = Rig()
        val ask = rig.ask().ask()
        val declined = rig.on(MicEvent.Declined("a", ask.token))
        assertTrue(declined.has(MicEffect.CancelAsk))
        assertEquals(TransferAnswer.NotAllowed, declined.answer().why)
        assertIs<MicState.Idle>(rig.session.state)

        val blocked = rig.ask(allowed = false, canAsk = false)
        assertEquals(TransferAnswer.NotAllowed, blocked.answer().why)
    }

    @Test
    fun a_retry_never_asks_and_is_refused_while_the_right_is_off() {
        val rig = Rig()
        val answered = rig.ask(allowed = false, retry = true)
        assertEquals(TransferAnswer.NotAllowed, answered.answer().why)
        assertTrue(answered.none { it is MicEffect.Ask })
    }

    @Test
    fun gone_cancels_the_question_and_lets_a_new_one_ask() {
        val rig = Rig()
        rig.ask(req = 30u)
        assertTrue(rig.on(MicEvent.Gone(31u)).isEmpty())
        assertIs<MicState.Asking>(rig.session.state)
        val cancelled = rig.on(MicEvent.Gone(30u))
        assertEquals(listOf(MicEffect.CancelAsk), cancelled)
        assertIs<MicState.Idle>(rig.session.state)
        rig.ask(req = 32u).ask()
    }

    @Test
    fun another_pc_is_busy_while_asking_or_live() {
        val rig = Rig()
        val ask = rig.ask(req = 41u).ask()
        val busyAsk = rig.ask(pc = "b", req = 40u, allowed = true).answer()
        assertEquals(TransferAnswer.Busy, busyAsk.why)
        val start = rig.allow(token = ask.token).start()
        rig.on(MicEvent.Opened(start.gen))
        val busyLive = rig.ask(pc = "b", req = 42u, allowed = true).answer()
        assertEquals(TransferAnswer.Busy, busyLive.why)
    }

    @Test
    fun right_off_mid_session_ends_it_and_refuses_retries() {
        val rig = Rig()
        val ask = rig.ask().ask()
        val start = rig.allow(token = ask.token).start()
        rig.on(MicEvent.Opened(start.gen))
        val revoked = rig.on(MicEvent.PermissionRevoked("a"))
        assertEquals(listOf<MicEffect>(MicEffect.Stop()), revoked)
        assertIs<MicState.Idle>(rig.session.state)
        // The retry is refused until the user starts anew.
        val refused = rig.ask(req = 51u, allowed = false, retry = true)
        assertEquals(TransferAnswer.NotAllowed, refused.answer().why)
        // A manual start asks again (the right is off).
        assertFalse(rig.ask(req = 52u, allowed = false, retry = false).ask().rightOn)
    }

    @Test
    fun a_broken_stream_waits_sixty_seconds_and_a_retry_resumes() {
        val rig = Rig()
        val start = rig.ask(req = 60u, allowed = true).start()
        rig.on(MicEvent.Opened(start.gen))
        val broke = rig.on(MicEvent.Broke(start.gen))
        assertTrue(broke.has(MicEffect.Stop(holdLocksForWait = true)))
        assertTrue(broke.has(MicEffect.Wait(start.gen)))
        val waiting = rig.session.state
        assertIs<MicState.Waiting>(waiting)

        // Another PC is busy while the phone waits.
        assertEquals(TransferAnswer.Busy, rig.ask(pc = "b", req = 61u, allowed = true).answer().why)

        val retry = rig.ask(req = 62u, allowed = true, retry = true)
        val restarted = retry.start()
        assertTrue(restarted.gen > start.gen)
        // The old timer no longer ends the new session.
        assertTrue(rig.on(MicEvent.WaitOver(start.gen)).isEmpty())
        rig.on(MicEvent.Opened(restarted.gen))
        rig.on(MicEvent.Broke(restarted.gen))
        assertIs<MicState.Waiting>(rig.session.state)
        rig.now += MIC_WAIT_MS
        assertEquals(
            listOf<MicEffect>(MicEffect.Stop(holdLocksForWait = false)),
            rig.on(MicEvent.WaitOver(restarted.gen)),
        )
        assertIs<MicState.Idle>(rig.session.state)
    }

    @Test
    fun locks_stay_held_during_the_wait_and_are_released_on_wait_over_stop_or_ended() {
        fun waiting(): Pair<Rig, Int> {
            val rig = Rig()
            rig.ask(req = 150u, allowed = true)
            val gen = (rig.session.state as MicState.Starting).gen
            rig.on(MicEvent.Opened(gen))
            val broke = rig.on(MicEvent.Broke(gen))
            assertEquals(
                listOf<MicEffect>(MicEffect.Stop(holdLocksForWait = true), MicEffect.Wait(gen)),
                broke,
            )
            return rig to gen
        }

        val (onWaitOver, gen) = waiting()
        onWaitOver.now += MIC_WAIT_MS
        assertEquals(
            listOf<MicEffect>(MicEffect.Stop(holdLocksForWait = false)),
            onWaitOver.on(MicEvent.WaitOver(gen)),
        )
        assertIs<MicState.Idle>(onWaitOver.session.state)

        val (onStop, _) = waiting()
        assertEquals(
            listOf<MicEffect>(MicEffect.Stop(holdLocksForWait = false)),
            onStop.on(MicEvent.Stop),
        )
        assertIs<MicState.Idle>(onStop.session.state)

        val (onEnded, _) = waiting()
        assertEquals(
            listOf<MicEffect>(MicEffect.Stop(holdLocksForWait = false)),
            onEnded.on(MicEvent.Ended("a")),
        )
        assertIs<MicState.Idle>(onEnded.session.state)
    }

    @Test
    fun the_wait_ends_after_sixty_seconds_of_clock() {
        val rig = Rig()
        rig.ask(allowed = true)
        val gen = (rig.session.state as MicState.Starting).gen
        rig.on(MicEvent.Opened(gen))
        rig.on(MicEvent.Broke(gen))
        rig.now += MIC_WAIT_MS - 1
        assertTrue(rig.on(MicEvent.WaitOver(gen)).isEmpty())
        rig.now += 1
        assertEquals(listOf<MicEffect>(MicEffect.Stop()), rig.on(MicEvent.WaitOver(gen)))
        assertIs<MicState.Idle>(rig.session.state)
    }

    @Test
    fun a_sleeping_phone_expires_the_wait_on_a_retry() {
        val rig = Rig()
        rig.ask(req = 70u, allowed = true)
        val gen = (rig.session.state as MicState.Starting).gen
        rig.on(MicEvent.Opened(gen))
        rig.on(MicEvent.Broke(gen))
        // The phone slept past the 60 s window: the retry starts a new session.
        rig.now += MIC_WAIT_MS + 1
        val started = rig.ask(req = 71u, allowed = true, retry = true)
        assertTrue(started.has(MicEffect.Stop()))
        assertTrue(started.start().gen > gen)
    }

    @Test
    fun stop_ends_capture_at_once_and_refuses_retries_until_a_manual_start() {
        val rig = Rig()
        rig.ask(req = 80u, allowed = true)
        val gen = (rig.session.state as MicState.Starting).gen
        rig.on(MicEvent.Opened(gen))
        assertEquals(listOf<MicEffect>(MicEffect.Stop()), rig.on(MicEvent.Stop))
        assertIs<MicState.Idle>(rig.session.state)
        val refused = rig.ask(req = 81u, allowed = true, retry = true)
        assertEquals(TransferAnswer.NotAllowed, refused.answer().why)
        // A manual start runs again.
        val manual = rig.ask(req = 82u, allowed = true, retry = false)
        assertEquals(82uL, manual.start().request)
        assertIs<MicState.Starting>(rig.session.state)
    }

    @Test
    fun stop_during_the_wait_refuses_the_retry() {
        val rig = Rig()
        rig.ask(req = 90u, allowed = true)
        val gen = (rig.session.state as MicState.Starting).gen
        rig.on(MicEvent.Opened(gen))
        rig.on(MicEvent.Broke(gen))
        assertEquals(
            listOf<MicEffect>(MicEffect.Stop(holdLocksForWait = false)),
            rig.on(MicEvent.Stop),
        )
        assertIs<MicState.Idle>(rig.session.state)
        assertEquals(
            TransferAnswer.NotAllowed,
            rig.ask(req = 91u, allowed = true, retry = true).answer().why,
        )
    }

    @Test
    fun background_refusal_with_the_right_on_falls_back_to_a_one_tap_notice() {
        val rig = Rig()
        val first = rig.ask(req = 100u, allowed = true).start()
        val failed = rig.on(MicEvent.StartFailed(first.gen, background = true))
        assertTrue(failed.has(MicEffect.Stop()))
        val oneTap = failed.ask()
        assertTrue(oneTap.rightOn)
        assertIs<MicState.Asking>(rig.session.state)

        // The tap starts without a new question and without storing anything.
        val tapped = rig.allow(token = oneTap.token)
        assertTrue(tapped.has(MicEffect.CancelAsk))
        assertTrue(tapped.none { it is MicEffect.PersistAllowed })
        val second = tapped.start()
        assertTrue((rig.session.state as MicState.Starting).fromTap)
        // A failure after the tap is final.
        val final = rig.on(MicEvent.StartFailed(second.gen, background = true))
        assertEquals(TransferAnswer.Failed, final.answer().why)
        assertTrue(final.has(MicEffect.Stop()))
        assertIs<MicState.Idle>(rig.session.state)
    }

    @Test
    fun a_denied_permission_or_missing_microphone_fails_the_request() {
        val rig = Rig()
        val ask = rig.ask(req = 110u).ask()
        val start = rig.allow(token = ask.token).start()
        val failed = rig.on(MicEvent.StartFailed(start.gen, background = false))
        assertEquals(TransferAnswer.Failed, failed.answer().why)
        assertTrue(failed.has(MicEffect.Stop()))
        assertIs<MicState.Idle>(rig.session.state)
    }

    @Test
    fun permission_off_while_asking_answers_not_allowed() {
        val rig = Rig()
        rig.ask(req = 120u).ask()
        val revoked = rig.on(MicEvent.PermissionRevoked("a"))
        assertTrue(revoked.has(MicEffect.CancelAsk))
        assertEquals(TransferAnswer.NotAllowed, revoked.answer().why)
        assertIs<MicState.Idle>(rig.session.state)
    }

    @Test
    fun the_pc_ending_or_unpairing_stops_capture_and_clears_the_refusal() {
        val rig = Rig()
        rig.ask(req = 130u, allowed = true)
        val gen = (rig.session.state as MicState.Starting).gen
        rig.on(MicEvent.Opened(gen))
        rig.on(MicEvent.Stop)
        assertEquals(
            TransferAnswer.NotAllowed,
            rig.ask(req = 131u, allowed = true, retry = true).answer().why,
        )
        // The PC said it ended the session: it may ask again by itself.
        rig.on(MicEvent.Ended("a"))
        val start = rig.ask(req = 132u, allowed = true, retry = true).start()
        assertEquals(132uL, start.request)
    }

    @Test
    fun ended_while_live_closes_quietly_and_another_pc_is_ignored() {
        val rig = Rig()
        rig.ask(req = 140u, allowed = true)
        val gen = (rig.session.state as MicState.Starting).gen
        rig.on(MicEvent.Opened(gen))
        assertTrue(rig.on(MicEvent.Ended("b")).isEmpty())
        assertEquals(listOf<MicEffect>(MicEffect.Stop()), rig.on(MicEvent.Ended("a")))
        assertIs<MicState.Idle>(rig.session.state)
    }

    @Test
    fun the_microphone_sends_ten_ms_bursts() {
        assertEquals(480, MIC_CHUNK_FRAMES)
        assertEquals(48_000, MIC_SAMPLE_RATE)
        assertEquals(10, MIC_CHUNK_FRAMES * 1000 / MIC_SAMPLE_RATE)
    }

    @Test
    fun the_microphone_right_is_stored_and_off_for_old_files() {
        val file = java.nio.file.Files.createTempFile("pcs-mic", ".json").toFile()
        try {
            file.writeText("[]")
            val store = PairedPcStore(file)
            store.upsert(PairedPc("aaaa", "Desk", listOf("h"), 4181, "f", null, 0))
            assertFalse(store.list().single().mayUseMic)
            store.upsert(store.list().single().copy(mayUseMic = true))
            assertEquals(true, PairedPcStore(file).list().single().mayUseMic)
            // A file from before the right: off.
            file.writeText(
                """[{"pcId":"aaaa","name":"Desk","hosts":["h"],"port":4181,"fingerprint":"f","pairedAtMs":0}]""",
            )
            assertFalse(PairedPcStore(file).list().single().mayUseMic)
        } finally {
            file.delete()
        }
    }
}
