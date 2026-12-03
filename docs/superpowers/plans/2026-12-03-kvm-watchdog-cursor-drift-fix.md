# KVM Capture Watchdog Fix: Replace `GetLastInputInfo()` with Cursor Drift + Elevated Foreground Checks

- **Issue:** [#141](https://github.com/DarkTama/Anyleap/issues/141) — *KVM: false-positive WATCHDOG_RELEASE kicks cursor back to host PC when a streaming HID gamepad/controller is connected*
- **Date:** 2026-12-03 (revised after live measurement on the host PC)
- **Target Branch:** `fix/kvm-watchdog-cursor-drift` (commit scope `fix(kvm)`)
- **Target File:** `src-tauri/src/kvm/hooks.rs` (no Cargo feature changes)
- **Status:** Ready for Implementation
- **Recommended Skills for Executor:** `test-driven-development`, `verification-before-completion`

---

## 1. Problem & Verified Root Cause

While the host PC shares mouse and keyboard with a Linked PC (`TrapPhase::Trapped`), the capture watchdog fires false-positive `WATCHDOG_RELEASE` (`reason=watchdog_release`) whenever a streaming HID controller is connected, even when AnyLeap runs as Administrator and nobody touches the controller.

### Code Path (`src-tauri/src/kvm/hooks.rs`)
- `WATCHDOG_INTERVAL_MS = 250`, `WATCHDOG_BLIND_THRESHOLD_MS = 1000` (`hooks.rs:49-53`)
- `WM_TIMER` watchdog branch (`hooks.rs:1309-1324`) calls `query_last_input_tick()` (`hooks.rs:2531`, Win32 `GetLastInputInfo`) and `evaluate_capture_watchdog()` (`hooks.rs:2141`): release when `GetLastInputInfo().dwTime - LAST_HOOK_TICK_MS > 1000`.
- `record_hook_tick()` (`hooks.rs:1420`) stores `GetTickCount()` on every `WH_MOUSE_LL` / `WH_KEYBOARD_LL` callback.
- While Trapped, the mouse hook swallows moves (`LRESULT(1)`), so the cursor stays at `(CLAMP_CENTER_X, CLAMP_CENTER_Y)` placed by `SetCursorPos` during engage (`hooks.rs:2793`).

### Measured Evidence (host PC, streaming HID controller in DInput mode, only `anyleap.exe` running)
- Fully idle for 3.0 s: `GetLastInputInfo().dwTime` advanced 192 times (64/s, `delta_ms` 15–16): it moves on every 15.6 ms tick.
- Controller interfaces: `MI_00` HID Gamepad (0x01/0x05) streams identical 10-byte reports at 500 Hz; `MI_01` HID Mouse (0x01/0x02) is not readable from user mode; `MI_02` vendor (0xFFA0) streams identical reports at 1000 Hz; `MI_03` silent.
- Log A-B-A (33 `WATCHDOG_RELEASE` total, all `gap_ms=1015..1235` = 1000 ms threshold + up to one 250 ms timer interval):
  - Controller ON 12:10–14:12: 24 releases.
  - Controller OFF 14:12–15:47: 0 releases, despite trapped idle gaps of 40.7 s (keyboard) and 34.3 s (mouse).
  - Controller ON again 15:47–15:52: 9 releases in 5 minutes.
- Unresolved: whether `dwTime` is advanced by `MI_00` gamepad reports or by zero-delta keepalives on `MI_01`. Either way, `WH_MOUSE_LL` sees nothing. That is why Raw Input mouse/keyboard tracking (the earlier Signal 1 idea) is **dropped**: under the `MI_01` hypothesis it would wake the hook thread hundreds of times per second just to discard keepalives, and it adds nothing for the UIPI case.

**Conclusion:** `GetLastInputInfo()` is not a reliable "physical mouse/keyboard input happened" signal. Remove it from the watchdog.

---

## 2. Design

Replace the `GetLastInputInfo()` comparison with two checks that only fire on real evidence of blinded hooks.

### Check 1: Cursor Drift
- Run when `snap.phase == TrapPhase::Trapped && snap.cursor_centered`.
- `GetCursorPos(&mut pt)`; drift = `max(|pt.x - CLAMP_CENTER_X|, |pt.y - CLAMP_CENTER_Y|)`.
- Release when drift `> WATCHDOG_CURSOR_DRIFT_PX` (8) **and** the hook tick has been stale for `> WATCHDOG_CURSOR_DRIFT_STALE_MS` (500). The staleness guard avoids races with in-flight hook callbacks.
- If the hooks are blind (UIPI, hook removed by `LowLevelHooksTimeout`), physical mouse movement moves the real cursor inside the `ClipCursor` rect → drift detected.

### Check 2: Elevated Foreground
- While Trapped, call `check_foreground_blocks_leap(our_pid)` (`hooks.rs:2589`). It returns `None` when AnyLeap is elevated, so this check only applies to non-admin runs.
- Release when it returns `Some(..)` **and** the hook tick has been stale for `> WATCHDOG_BLIND_THRESHOLD_MS`. Covers keyboard-only use while an elevated window (UAC, Task Manager) holds focus and blinds the hooks.

### Pure Helper (testable)
```rust
#[cfg(any(windows, test))]
fn evaluate_cursor_drift_watchdog(
    can_check: bool,            // Trapped && cursor_centered
    last_hook_tick: Option<u32>,
    now_tick: u32,
    cursor: (i32, i32),
    center: (i32, i32),
) -> Option<u32>                // Some(stale_ms) => release
```
Use `wrapping_sub` on `u32` ticks as today. Change `evaluate_capture_watchdog` to `(is_trapped, last_hook_tick, now_tick, threshold_ms)`, so it returns the stale duration and is reused by Check 2.

### Removals
- Delete `query_last_input_tick()` and the `GetLastInputInfo` / `LASTINPUTINFO` imports.
- Fix the stale test comment `// Normal idle: GetLastInputInfo().dwTime remains at last hook timestamp.`

### Debug Logging
- Keep `DebugEvent::Release { reason: "watchdog_release" }` unchanged.
- Note text gains the trigger: `WATCHDOG_RELEASE gap_ms={ms} source=cursor_drift drift_px={d}` / `source=elevated_foreground proc={name}`.

### Known Ceiling
- Another process calling `SetCursorPos` while Trapped with no physical input for 500 ms would trigger a release. This is acceptable: the release is safe, and the old watchdog had a broader false-positive surface.
- A blind keyboard hook with a non-elevated foreground and no mouse movement goes undetected. The user recovers by moving the mouse (drift check fires).

---

## 3. TDD Test Plan (`hooks.rs` tests module)

1. `evaluate_cursor_drift_watchdog`:
   - `can_check == false` → `None`; `last_hook_tick == None` → `None`
   - Drift `<= 8` px with a stale hook → `None`
   - Drift `> 8` px with a fresh hook (`<= 500` ms) → `None`
   - Drift `> 8` px with a stale hook (`501` ms) → `Some(501)`
   - `u32` tick wraparound (`u32::MAX - 400` → `200`) → `Some(601)`
2. `evaluate_capture_watchdog` (now hook-staleness only): not trapped → `None`; `None` tick → `None`; `1000` → `None`; `1001` → `Some(1001)`; wraparound.
3. Regression for #141: Trapped, cursor exactly at the center, hook stale 30 s → drift check `None` (idle with a controller attached never releases).

---

## 4. Implementation Checklist

1. Work on this worktree's branch, rebased on latest `origin/main`.
2. Write the failing tests above and confirm they fail.
3. Implement the helpers and rewire the `WM_TIMER` watchdog branch (`hooks.rs:1309-1324`); remove the `GetLastInputInfo` code.
4. Run all quality gates (below).
5. One squashed commit: `fix(kvm): detect blind capture hooks via cursor drift instead of GetLastInputInfo (#141)`.
6. Push and open a PR with `gh pr create` (do not merge).

---

## 5. Verification

### Automated (`AGENTS.md` §2)
- `npm test`
- `cargo test --manifest-path src-tauri/Cargo.toml`
- `cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check`
- `cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets --locked -- -D warnings`
- `cargo check --manifest-path src-tauri/Cargo.toml`
- `npm run build`

### Manual (two PCs)
1. Controller ON: leap to the Linked PC, stay idle more than 30 s, then type and pause repeatedly for 5 minutes → 0 `WATCHDOG_RELEASE`.
2. Controller OFF: same → stays trapped.
3. Non-admin AnyLeap: while trapped, open an elevated window on the host (UAC / Task Manager) → safe release with `source=elevated_foreground` or `source=cursor_drift`.
4. Normal input: mouse move, clicks, wheel and typing forward with no regressions.
