# SPEC-38 PR 2: KVM Audit Items, Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: executing-plans. Steps use checkbox (`- [ ]`) syntax.

**Goal:** Close the five open KVM audit findings (`docs/BACKLOG.md`, "KVM (from the audit, SPEC-37)") with one failing test each first.

**Architecture:** Five independent fixes in the Rust link code, one commit each, in the order below. The only wire change is one new packet from the Linked PC and one new close reason.

**Tech Stack:** Rust (tokio, quinn, serde_json), a few lines of TypeScript only where a text is shown.

**Spec:** `docs/specs/SPEC-38-background-work-in-rust.md` ("Taken along, same code" and §5, PR 2). One Linked PC at a time: `docs/specs/SPEC-23-shared-mouse-keyboard-ux.md`.

## Global Constraints

- AnyLeap is running on this machine while you work. A test never writes or reads the real clipboard, never calls `SystemParametersInfoW`, never uses `default_staging_root()` (temporary folders only), never binds UDP 4177, 4179 or 4181 (port 0 on loopback).
- `state.kvm` is a std mutex near the input hooks: nothing slow under it (no file deletion, no cursor reload, no `.await`). Never hold two of `state.kvm`, the engine's rules and the settings store at once.
- An older peer (1.4.0) must keep working: unknown packets are skipped there, and new fields are optional.
- No new dependency. No third-party product names, host names or personal data in code, comments, tests, commits. A comment only for what the code cannot say.
- Smallest change that fixes the cause; no refactoring beside it.

## Review Focus

- Unlink with a large staged transfer, then Link again within a second: the new link's files, offers and pointer images survive.
- The linked PC itself reconnects after a lost link while its old session has not timed out: it gets in.
- A second write to the clipboard fails while an earlier one is still being suppressed: the earlier echo stays suppressed.
- A monitor is unplugged on the Linked PC while the pointer is there: the pointer can still leave.
- The Linked PC sends the same monitors again, or an empty list: nothing moves and no notice appears.

---

### Task 1: Clipboard echo

**Files:** `src-tauri/src/kvm/clipboard.rs`

Cause: one flag and one 600 ms timer per write; the first timer clears the flag of the second write.

**Produces:** a private `EchoGuard` holding "suppressed until" as one instant, with functions that take `now: Instant`; `should_suppress_echo()` keeps its signature. The three `tokio::spawn` timers and `SUPPRESS_ECHO` go away.

- [ ] Failing test `a_second_write_keeps_its_own_echo_window`: write at t0 and at t0 + 400 ms; suppressed at t0 + 700 ms and at t0 + 999 ms; free at t0 + 1001 ms.
- [ ] Test `a_failed_write_leaves_the_earlier_window`: write at t0, a failed write at t0 + 100 ms; suppressed at t0 + 500 ms, free at t0 + 601 ms. A failed write alone suppresses nothing.
- [ ] Implement. The window counts from the end of the write; while a write is running the echo is suppressed too.
- [ ] Commit.

### Task 2: One offer per copy in a mutual link

**Files:** `src-tauri/src/kvm/commands.rs` (`start_clipboard_sync` in the server start, ~2063)

Cause: when two PCs control each other, both clipboard loops of a PC talk to the same peer, so every copy is sent twice and the second offer cancels the first. Separate slots would hide the cancelled bar and still send everything twice. The server's loop stands down while this PC holds a live link of its own.

**Produces:** `fn server_shares_clipboard(kvm: &KvmState) -> bool`: a controller is connected, and there is no `client` with `is_connected`. The server's `peer_connected` gate uses it.

- [ ] Failing test `one_copy_is_offered_once_in_a_mutual_link` over that function: only incoming → true; incoming and own live link → false; incoming and an ended own link → true; nothing → false.
- [ ] Check every consumer of an outgoing offer (`ClipFetchRequest`, `TransferCancel`, session clean-up when only one direction ends) works when the offer went out over the client's link; report what you read. Correct the backlog's reasoning in the commit message.
- [ ] Commit.

### Task 3: Unlink does not wait for the disk

**Files:** `src-tauri/src/kvm/commands.rs`, `staging.rs`, `cursor_scheme.rs`

Cause: `cleanup_spec25a_on_disconnect_with_app` deletes staged folders and `restore_system_cursors` reloads the pointers (with a system-wide broadcast) while `state.kvm` is held. Callers: `disconnect_client_in_state`, `disconnect_peer_in_state`, `stop_server_in_state`, `forget_peer_in_state`, the replace path in `connect_peer`, the `SessionDisconnect` arm of the client's receive loop.

Rule: under the lock, everything in memory is cleared as today and it is **decided which folders go**; after the lock those folders, and only those, are deleted and the pointers are restored. A clean-up that looks at the disk after the lock would delete the next link's files.

**Produces:** a `#[must_use]` value (suggested name `Leftovers`) returned by the `*_in_state` functions and run by the caller after the lock is released. The part that touches the disk takes the staging root as a parameter, so it is testable despite the `cfg!(test)` return.

- [ ] Failing test `unlink_leaves_the_disk_work_for_after_the_lock`: a staged folder in a temporary root still exists after the decision and is gone after the leftovers ran.
- [ ] Test `late_clean_up_spares_the_next_link`: decide, then create another staged folder and new pointer files as a next link would, then run the leftovers: the new ones exist, the old ones do not. `open-*` folders stay, as today.
- [ ] Pointer images share one folder (`_cursors`) and one `.applied` marker that a crash recovery depends on: the marker must not disappear before the pointers are restored. If the next link has already applied its pointers, a late restore must not leave the cache saying otherwise.
- [ ] Grep: no `remove_dir_all`, `restore_system_cursors` or `clear_remote_cursors` is reachable while `state.kvm` is held. List the call sites in the report.
- [ ] Commit.

### Task 4: A third PC stays out of a link

**Files:** `src-tauri/src/kvm/server.rs`, `client.rs`, `commands.rs`

Cause: `pairing_refusal` runs only on the dialling PC. The accepting PC lets any paired or pairing PC in beside its link; the end of that short session also clears the link's transfers.

Rule: the accepting side refuses a session from PC C while it has a session from, or its own link to, a PC other than C. The linked PC itself always gets in (reconnect, mutual link). The check comes before the PIN: no failure is counted, nothing is added to the trusted PCs, no session begins. Refused by closing with code 5 and reason `busy`, not with `PairAck { accepted: false }`, which a dialler shows as a wrong PIN.

**Produces:** a provider in `ServerContext` like `monitor_provider` that returns the id of the PC this one controls; `begin_session` keeps two simultaneous diallers from both getting in. The dialler turns the reason into `"That PC is linked with another PC. Unlink it there first."`, which must not contain "not paired" (the engine would block the PC instead of trying again).

- [ ] Failing test `a_third_pc_is_refused_while_linked` with real loopback endpoints: A linked; C with the right PIN gets that message, is not trusted, the PIN still works after A has left, A's session is still alive.
- [ ] Tests: a trusted third PC is refused the same way; A connecting again replaces its own session; a PC that this one controls may connect back; C is refused while this PC controls another one.
- [ ] Engine test: that error is retried with the usual delay and does not block the PC.
- [ ] Commit.

### Task 5: Monitor changes on the Linked PC

**Files:** `protocol.rs`, `lib.rs` (the 2 s loop, `layout_changed`), `commands.rs`, `link_engine.rs`, `src-tauri/src/state.rs` if needed

**Produces:** `KvmPacket::MonitorsChanged { monitors: Vec<MonitorDisplay> }`, sent by the Linked PC to its controller when `layout_changed` reports a change. On the Main PC the client's receive loop stores a non-empty list as `client.peer_monitors` and does nothing else; the engine's `relayout` (next tick) compares the peer's monitors as well as its own and stays the only place that chooses, applies, saves and gives notice. The receiver refreshes its stored monitors and union when new `Seams` arrive while the pointer is there.

- [ ] Failing engine test `a_changed_monitor_on_the_linked_pc_brings_its_saved_layout`: a saved layout for the new arrangement is applied; without one the preset on the side in use, with the notice `Display layout changed on Linked PC — reset to <SIDE> preset.` (the text for this PC's own monitors stays).
- [ ] Tests: the same monitors again or renamed displays only → nothing applied; an empty list is ignored; the packet's JSON round trip; `read_frame_skip_unknown` with an enum lacking the variant goes on to the next packet.
- [ ] Receiver test: with the pointer on the Linked PC, new seams and monitors let it leave over the new edge.
- [ ] Check what `apply_controller_topology` does to a pointer that is over there at that moment and to held keys; report it, and fix it if the pointer would be stuck.
- [ ] Commit.

### Task 6: Finish

- [ ] Strike the five items in `docs/BACKLOG.md` as the file does with others; `CONTEXT.md` where a term changed; SPEC-38 status line.
- [ ] All gates of `AGENTS.md` §2 plus `cargo test --manifest-path src-tauri/Cargo.toml --locked`.
- [ ] Commit.
