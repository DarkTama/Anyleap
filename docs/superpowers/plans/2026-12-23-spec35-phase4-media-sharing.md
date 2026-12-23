# SPEC-35 Phase 4: Media and sharing — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: `executing-plans`. Load `anyleap-android` first. Steps use checkbox (`- [ ]`) syntax.

**Goal:** Gallery, Share to PC, clipboard to the PC, files to the phone and the Apps list work over the Companion link, without `adb`.

**Architecture:** Every transfer is its own bidirectional QUIC stream on the existing phone connection: one JSON head frame, raw bytes, one JSON answer. The control stream carries no file bytes. On the phone Kotlin opens files and passes descriptors to Rust, which does the copying. On the PC a new `phone_link/transfers.rs` receives and requests; the existing Gallery and Apps screens stay and get a second source.

**Tech Stack:** Rust (`quinn`, UniFFI 0.33), Kotlin/Compose, `MediaStore`, Tauri 2, React.

**Spec:** `docs/specs/SPEC-35-android-companion.md` (media table, Phase 4), design `docs/superpowers/specs/2026-12-04-spec35-companion-primary-design.md` items 7b, 8, 9, 10. Mockup: `phase4-mockup.html` in the coordinator's handoff folder. Emulator facts: tracker, "Phase 4 spike".

## Global Constraints

- `PHONE_PROTO_VERSION` becomes 7; `PHONE_PROTO_MIN` stays 1. An older peer keeps working and is never sent a transfer stream; its features are absent, not broken.
- A transfer stream is accepted only on a connection that has been welcomed, and only from the certificate of that connection.
- The phone serves media only by an id it can resolve inside what the user allowed at that moment. No request carries a path. No all-files access, no `QUERY_ALL_PACKAGES`, no `ACCESS_MEDIA_LOCATION`.
- Names from the other side are untrusted: PC uses `sanitize_pc_filename` rules and `transfer_paths`; the phone keeps only the last path segment and lets `MediaStore` resolve collisions.
- A partial file is never visible under its final name on either side.
- File names, text, and media are never logged. Counts, sizes and result codes only.
- Transfers never hold up notifications or Money: streams get a lower priority on the sender, and at most 8 transfer streams are open per connection (both directions together) under a connection receive window raised to 16 MiB, so stalled readers (8 × 1.25 MB) cannot use it up.
- A stream of unknown size stops with `NoSpace` when less than 500 MB is left on the receiving disk; a known size is checked before the first byte and while writing.
- Files tab and all `adb` paths stay until Phase 5.

## Decisions (taken by the coordinator, open to the maintainer's change)

1. **Photos are off until the user chooses on the phone:** Off, All photos and videos, Only ones I choose. The choice counts for every paired PC (design 7b).
2. **"Only ones I choose" uses the system Photo Picker** with persisted grants. The store policy asks for a way to use the app without broad access, and Android says access given through "Select photos" ends eventually, while picker grants survived a reboot in the spike. Where the system picker is missing the contract falls back to the document picker; its grants are persisted the same way. How many grants the platform keeps is not known here: after adding, the app compares with `persistedUriPermissions` and says how many could not be kept.
3. **Whole list at once.** The phone streams its media list in chunks and the PC caches it, so albums, filter, sorting and paging keep using today's PC code. A version token avoids sending an unchanged list again.
4. **Location is not sent.** Android blanks what cameras write (Exif GPS, the MP4 location atom) in the originals; asking for it is not worth another permission. Location in XMP is not blanked and is left as it is: the receiver is the user's own PC. HEIC was not measured. Exception found on 2026-12-24: photos picked one by one on Android 11 (system file picker) keep their Exif GPS; also left as it is, for the same reason.
5. **Descriptors are opened while the share screen is alive.** A share grant ends with the screen; an open descriptor does not. If the process dies, the transfer is lost and the phone says so at the next start only if a record of it exists (none is kept in this phase).
6. **No queue for offline PCs.** The share screen waits while it is open and lists PCs as they connect. Keeping copies of shared files for later is not part of this phase.
7. **Text goes to the PC clipboard,** never into a notice. Clipboard sync between PCs then treats it like any text copied on that PC. Text marked sensitive on the phone is put on the clipboard with the Windows format that keeps it out of clipboard history, and with a private format of ours; `kvm/clipboard.rs` does not pass on a clipboard that carries the private one. Text a password manager on this PC marks the same public way is still shared between computers, as before.
8. **Files from the PC always land in the phone's Download folder.** The existing "phone upload folder" setting belongs to the `adb` road and may point where the Companion may not write.
9. **Apps** reuse `ForwardingApps` with a new `launcher` flag; icons are fetched one by one and cached on the PC. Opening an app still needs `adb` (design 10).
10. **Which road the Gallery uses:** the Companion when it is connected, speaks version 7 and photos are not Off; otherwise `adb` while that is connected; otherwise the empty state from the mockup.
11. **A connected PC that is too old for transfers** (below version 7) is shown on the share screen and by the tile as unavailable with "Update AnyLeap on this PC". It is not counted as the one connected PC.
12. **The tile sends at once** when one PC can take it: the tap is the decision. A share waits 2 seconds, counted only while its screen is visible.
13. **A share of more than 100 files is refused whole,** never cut to 100.
14. **Back leaves the share screen** and a running transfer goes on; only Cancel stops it.
15. **The phone announces its media mode again whenever the allowed set changes,** also when the mode stays the same. The PC then asks the list again and drops what is gone, from its cache too.
16. **Something that arrives while the PC window is hidden** is told by a system notification with counts, no names.

## Review Focus

1. The link drops in the middle of a file: the partial file is gone or hidden on both sides, and both sides say it failed.
2. A shared source of unknown size, or one that ends early: a clean end is success only when a known size matches.
3. Two files with the same name in one batch, names with path separators, reserved Windows names, trailing dots, 300 characters.
4. The user turns photos off, or removes a picked photo, while the PC gallery is open: the next request is refused and the PC shows the new state.
5. A 4 GB video while notifications arrive: they still come within 2 s, and memory use stays flat on both sides.

---

### Task 1: A PC stand-in for the emulator, then transfer streams in `anyleap-proto` (worker B)

**Files:** Create `crates/anyleap-proto/src/transfer.rs` (heads, limits, copy loop, tests), `src-tauri/src/phone_link/dev_server.rs` (`#[cfg(test)]`). Modify `phone.rs` (version 7, `MediaAccess`), `settings.rs` (`launcher`), `client.rs`, `tls.rs`, `.github/workflows/android-ci.yml` (export names).

**Interfaces — Produces:**
```rust
// First frame of a stream the phone opens.
pub enum FromPhone { File { batch: u64, index: u32, count: u32, name: String, mime: String, size: Option<u64> },
                     Text { text: String, sensitive: bool } }
// First frame of a stream the PC opens.
pub enum FromPc { MediaList { known: Option<String> }, MediaThumb { id: String, max_px: u32 }, MediaOriginal { id: String },
                  AppIcon { package: String, max_px: u32 },
                  File { batch: u64, index: u32, count: u32, name: String, mime: String, size: Option<u64> } }
// Answer frame. For MediaThumb/MediaOriginal/AppIcon it comes first and the bytes follow it.
pub enum TransferAnswer { Saved, Bytes { size: Option<u64>, mime: String }, Unchanged, List { version: String, total: u32 },
                          NotAllowed, Gone, NoSpace, Failed }
pub struct MediaItemWire { pub id: String, pub video: bool, pub name: String, pub album: String, pub mime: String,
                           pub taken_ms: i64, pub modified_ms: i64, pub size: u64, pub width: u32, pub height: u32, pub duration_ms: Option<u64> }
pub enum MediaMode { Off, All, Limited, Chosen }          // PhoneMsg::MediaAccess { mode: MediaMode }
pub enum TransferState { Waiting, Running { done: u64 }, Saved, Failed { why: TransferAnswer }, Cancelled }
pub const MAX_TEXT_BYTES: usize = 1024 * 1024; pub const LIST_CHUNK: usize = 500; pub const MAX_PC_REQUESTS: usize = 8;
```
After `List`, frames of `Vec<MediaItemWire>` (at most `LIST_CHUNK`) follow until the stream ends; fewer than `total` items means it was cut and the PC keeps its old list.

Phone API (UniFFI; descriptors are `i32`, only on Unix, and Rust owns and closes them in every case, also on error; the core below takes `tokio::fs::File` so it is tested on Windows):
```rust
fn send_file(&self, pc_id: String, transfer: u64, head: FromPhone, fd: i32);   // reports on_transfer
fn send_text(&self, pc_id: String, transfer: u64, text: String, sensitive: bool);
fn cancel_transfer(&self, transfer: u64);
fn answer_file(&self, request: u64, fd: i32, size: Option<u64>, mime: String);  // original
fn answer_bytes(&self, request: u64, bytes: Vec<u8>, mime: String);             // thumbnail, icon
fn answer_list(&self, request: u64, version: String, items: Vec<MediaItemWire>);
fn answer_not(&self, request: u64, why: TransferAnswer);
fn accept_file(&self, request: u64, fd: i32);                                   // PC to phone: copy into fd
fn confirm_file(&self, request: u64, saved: bool);                              // after Kotlin published or deleted it
fn set_media_access(&self, mode: MediaMode);
// LinkListener
fn on_transfer(&self, transfer: u64, state: TransferState);
fn on_pc_request(&self, pc_id: String, request: u64, what: FromPc);
fn on_file_copied(&self, request: u64, complete: bool);
fn on_request_gone(&self, request: u64);                                        // cancelled or link lost
```

- [ ] **Step 0, before any protocol change, own commit and report.** `dev_server`: an ignored test that starts the real `PhoneLink` server on a port from `ANYLEAP_DEV_PORT`, bound to 127.0.0.1, with a temporary folder and a temporary Money vault. It announces nothing on the LAN, prints the PIN, prints counts of what arrives for `ANYLEAP_DEV_SECONDS`, and never touches the app's data folder. On the emulator, pair the Companion with it through `10.0.2.2` and the PIN. Record: link up, Overview received, and the Phase 3 sync with made-up transactions (rows equal on both sides, one correction made on the PC side taken by the phone, a link cut in between). If QUIC does not work over `10.0.2.2`, stop and report. Commit `test(companion): add a stand-in PC for the emulator (SPEC-35)`.
- [ ] Tests first, over a real loopback connection: a file with known and with unknown size; 3 files at once; a sender that resets halfway gives `Failed`, not `Saved`; a known size that does not match gives `Failed`; cancel from each side; the ninth stream waits; 8 streams whose readers have stopped, and the control stream still answers within 1 s; a version 6 peer is never sent a stream; a head over the frame limit closes that stream only; the control stream answers within 1 s while 200 MB is moving; list cut short.
- [ ] Implement. Streams get `set_priority(-1)`. Progress at most four times a second.
- [ ] Commit `feat(companion): add transfer streams to the phone protocol (SPEC-35)`

### Task 2: Share to PC and the clipboard tile on the phone (worker B, after Task 1)

**Files:** Create `platform/Transfers.kt`, `platform/ClipboardTile.kt`, `ui/share/{ShareActivity,ShareModel,ShareScreen}.kt`, `ui/share/ClipboardActivity.kt`. Modify the manifest, `Link.kt`, `LinkService.kt`.

- [ ] `ShareActivity` takes `ACTION_SEND` and `ACTION_SEND_MULTIPLE` for any type and `text/plain`; `content://` uris only, never `file://` or this app's own provider. At most 100 files. Opens all descriptors before anything else; one that cannot be opened is listed as not sent.
- [ ] The activity is exported, so any app can start it. Load `android-intent-security` and write down the result: a start without a user's own share (no grant on the uri, extras of the wrong type, huge lists) sends nothing. With one connected PC the send starts after 2 seconds, in which the screen shows the PC's name and Cancel.
- [ ] One connected PC: as above. Several: choose. None: the waiting state. Mockup section 1.
- [ ] `Transfers` runs outside the activity, two files at a time per PC, one progress notification per batch with Cancel, a result notification only when something failed or the app is not visible.
- [ ] Tile: opens `ClipboardActivity`, reads once it has window focus, sends to the one connected PC or asks which, closes. Empty and non-text clipboard: mockup section 3. A "Add the tile" button on Home from Android 13 through `requestAddTileService`.
- [ ] Unit tests for the model (0/1/many PCs, mixed results, cancel, retry only the failed ones). Emulator walk with `dev_server`: 3 files, a 500 MB file with the app closed, a pipe source, link cut halfway, locked phone with the tile.
- [ ] Commit `feat(companion): share files and text to the PC (SPEC-35)`

### Task 3: The PC side of sharing, both directions (worker A, after Task 1)

**Files:** Create `src-tauri/src/phone_link/transfers.rs`, `src/components/phone/CompanionTransfers.tsx`. Modify `server.rs` (accept and open streams), `mod.rs`, `src-tauri/src/kvm/clipboard.rs` (sensitive text), `PhoneView.tsx` (drop, "Send files"), `src/lib/tauri.ts`.

**Interfaces — Consumes:** Task 1. **Produces:** `LinkServer::request(device_id, FromPc) -> Result<(TransferAnswer, RecvStream), String>`; commands `phone_link_send_files(serial, paths)`, `phone_link_cancel_transfer(id)`; event `phone-link-transfer`.

- [ ] Streams from the phone arrive through the handler hook Task 2 adds in `server.rs`. Streams the PC opens take a slot from the same `Slots` in `Peer`; the PC opens none towards a phone below version 7.
- [ ] Receive: free-space check when the size is known, write to a hidden partial name in the receive folder, `unique_dest_path`, rename, then answer `Saved`. Partial files from a crash are removed at the next start (only this feature's own name pattern). Do not use `kvm::files::receive*`: those follow the shared-mouse clipboard and drag settings.
- [ ] One notice per batch with "Open folder" (the last known batch wins after 2 s of quiet), one Activity Timeline entry. Text: decision 7, in `kvm/clipboard.rs` (`set_clipboard_text` variant with `ExcludeClipboardContentFromMonitorProcessing`; the sync loop skips a clipboard that has it), with a unit test for the skip decision. The two-PC check goes on the manual list.
- [ ] Send: files only, folders are refused with a message; each reports its own result. A drop goes over the Companion when it is connected with version 7, else over `adb` as today.
- [ ] Tests over the real link with temporary folders for every Review Focus line that concerns the PC.
- [ ] Commit `feat(companion): receive shared files and send files to the phone (SPEC-35)`

### Task 4: Files from the PC, photos and icons on the phone (worker B, after Task 2)

**Files:** Create `platform/{Downloads,Media}.kt`, `data/MediaChoice.kt`, `ui/photos/{PhotosModel,PhotosScreen}.kt`. Modify the manifest, `Link.kt`, `InstalledApps.kt`, Home.

- [ ] Downloads: insert pending, `accept_file`, then publish or delete, then `confirm_file`. Own pending leftovers are deleted when the service starts. A notification per batch opens Download.
- [ ] Photos screen: mockup section 5. Permissions per Android version: `READ_EXTERNAL_STORAGE` up to 12L, `READ_MEDIA_IMAGES`/`VIDEO` from 13, plus `READ_MEDIA_VISUAL_USER_SELECTED` from 14. The state is read again on every resume and before every request; it is never stored as granted.
- [ ] Media: list, thumbnail (`loadThumbnail`, JPEG) and original by id (`img:<n>`, `vid:<n>`, and `pick:<hash of the uri>`, never a list position: the PC caches by id); at most 4 thumbnails at once; an id outside what is allowed now is `NotAllowed`, a deleted one `Gone`.
- [ ] Icons only for packages in the list the PC already has.
- [ ] Unit tests for the state table and id checks; emulator walk: all three modes, limited access, off while the PC reads, 2,000 generated pictures (list time and size), a reboot.
- [ ] Commit `feat(companion): serve photos, files and app icons from the phone (SPEC-35)`

### Task 5: Gallery and Apps on the PC (worker A, after Task 3; can start against a stand-in phone)

**Files:** Create `src-tauri/src/phone_link/media.rs`. Modify `phone_hub/{media,thumbs,apps}.rs` (choose the road), `linking.rs`, `GalleryView.tsx`, `AppsView.tsx`, `AppAvatar.tsx`.

- [ ] `phone_list_albums`, `phone_list_media`, `phone_media_thumbnail`, `phone_open_media` answer from the Companion by decision 10; new `phone_save_media(serial, id, dest)` replaces `pullDeviceFile` in the Gallery for both roads. Ids of the two roads never share a cache entry.
- [ ] Video thumbnails, which the `adb` road does not have, are shown on the Companion road.
- [ ] States: mockup section 6; the card reacts to `MediaAccess` at once.
- [ ] Apps: list and icons from the Companion; "Open in Flex/Mirror" stays off with its reason while `adb` is not connected.
- [ ] Commit `feat(companion): show the phone's gallery and apps over the Companion (SPEC-35)`

### Task 6: Proof and documents (coordinator)

- [ ] Emulator against `dev_server`: every Review Focus line, results in the tracker.
- [ ] Tracker, manual phone checklist (API 29 paths, the test phone's picker and share sheet, a real 1 GB video over Wi-Fi, battery), `CONTEXT.md`, README, ADR for the transfer streams.
