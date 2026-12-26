# SPEC-39: Audio Bridge Without Drop-outs

Status: Implemented, listening check on two PCs open. Extends `SPEC-25b`. Phone audio is `SPEC-34`, not this.

## 1. Problem

Sound streamed from the Linked PC to the Main PC breaks up now and then. Found by running the real `JitterBuffer` in a simulation and by measuring the network:

| Cause | Effect today |
|---|---|
| The Linked PC sends nothing during silence and does not advance `seq`; the player goes on counting | After a pause of 60 to 300 ms, about 350 ms of sound is thrown away as "late" |
| Two sound cards never run at exactly the same speed; nothing corrects it | At 100 ppm (30 ppm) difference the break-up starts after about 6 (19) minutes and returns. The real difference is not measured |
| The buffer always holds 40 ms; Wi-Fi had one burst of about 2 s with delays up to 90 ms | Sound that arrives late is lost |
| The capture and playback threads ask for no audio priority | Not proven to cause drop-outs |

Typing into the Linked PC as a trigger is a suspicion only: nothing records a drop-out today.

## 2. Goal

No drop-out from pauses or clock difference. A network delay up to about 150 ms costs at most one short gap, not repeated ones. On a good network the delay stays as it is today. No new setting.

## 3. Design

**Pauses.** When sound resumes, the Linked PC advances `seq` by the length of the pause (wall time in 5 ms steps). `seq` then stands for time, so a pause and a network stall can be told apart. The player no longer counts on through an empty buffer: it waits, and starts again at the next frame once the buffer has filled to its target.

**Buffer size.** The target starts at 40 ms and never goes below it. When the buffer runs empty while sound was still due, the target grows by the delay seen plus 10 ms, up to 150 ms. After 60 s without trouble it shrinks by 5 ms every 10 s. Frames that come late after a stall are played, not dropped, unless the buffer is more than 100 ms over its target; then it skips once to the target.

**Clock difference.** Windows can fine-tune the speed of a playback stream (`IAudioClockAdjustment`). The player sets it from the average fill of the buffer, at most 0.3 % either way (about 5 cents, not noticeable in music), in small steps. Checked on 2026-12-26 with a silent stream using the flags of today's player: 47,760, 48,010 and 48,240 Hz were each followed exactly. If a device refuses it, the player skips or repeats one frame when the fill leaves its range.

**Thread priority.** Both audio threads register with the Windows multimedia scheduler (`Pro Audio`), and go on without it if that fails.

**Counters.** The debug log gets one line per 10 s in which something happened: gaps, late and lost frames, target, fill, speed on the Main PC; capture gaps on the Linked PC. No sound content. With the input lines already there, the typing suspicion can be checked from one log.

**Versions.** The packet format does not change. An older player treats the jump in `seq` as a new start or as a gap, both without the 350 ms loss for long pauses. With an older Linked PC, a pause looks like a stall, so the target may rise to 150 ms.

## 4. Not included

Compression, resending lost frames, a delay setting, more than two channels.

## 5. Proof

Simulations of the real buffer with an artificial clock, each failing on today's code first: pauses of 60, 300 and 2,000 ms; a clock difference of 100 ppm both ways over two hours; the measured 90 ms burst; 1 % loss; frames out of order; `seq` wrap-around. Then one listening check on the two PCs with the debug log on.

## 6. Cost

On a bad network the sound comes up to about 110 ms later than today until the network has been calm for a while. For a video playing on the Linked PC and heard on the Main PC this can be visible.
