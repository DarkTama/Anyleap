# SPEC-45 step 4: the phone's picture through the helper

Picture only. Phone code is behind `BuildConfig.HELPER`. Server facts are read from the 5.0.1 source (Apache-2.0).

## 1. Proof that the other side is `shell` (commit 1)

Today's check (`settings put global`) is replaced. Over the `adb` connection runs one fixed command:
`content call --uri content://dev.anyleap.companion.shellcheck --method seen --arg <16 random bytes, hex>`.
A provider in `src/helper/AndroidManifest.xml` records the nonce only when `Binder.getCallingUid() == Process.SHELL_UID`; `ShellCheck.seen` reads that record. The calling uid is set by the kernel, so an app cannot imitate it with any permission it was granted. The provider also asks for `DUMP`, only to keep other apps out early.

The helper's own port needs no second proof: the token is made per start, goes only to standard input of the process started over that proven connection, and the helper must prove it knows it before anything is sent or taken. A stored token of an older build is not used (the package path changes with an update). `/proc/net` and `getConnectionOwnerUid` are closed to ordinary apps, so the uid of the listener cannot be read directly.

Not tried on a device: that the call arrives from `adbd`'s `exec:` service. Secondary users are not covered (neither is `pm grant` today).

## 2. Server file

- Gradle takes `src-tauri/binaries/scrcpy-server` (or, where it is missing, as in Android CI, the official 5.0.1 release file), fails unless its SHA-256 is the pinned one, and packs it as asset `mirror-server.bin`, only in builds with the helper. `BuildConfig` carries hash and version.
- The helper reads it from the package, creates `/data/local/tmp/anyleap-mirror-<8 hex>.jar` (mode 0600, fails if it exists), hashes what is on disk, starts it, deletes it once the server answered. Wrong hash: deleted, nothing started.
- A starting and a quitting helper delete `anyleap-mirror-*.jar` and end processes named `anyleap_mirror` of the shell user. Nothing of the `adb` way matches either name.
- Licence: notice in `THIRD-PARTY-NOTICES.md` and in a new page **Licences** (Companion settings; it has none today).

## 3. Words and fields

**PC → phone, protocol 14:** `FromPc::Mirror { want: ScreenWant, codec: "h264", retry }`, sent only to a phone of 14 or newer. Limits as `Screen`. `ScreenEnd` ends it. Answers as `Screen`, plus `Gone`: no helper here. The PC then sends `Screen` (first ask only; on a retry it ends). No "ready" announcement that could go stale. `Screen` is unchanged, so an older PC gets SPEC-43.

**Companion → helper, after sign-in:** `MIRROR <max_side> <fps> <bit_rate> h264 main` → `OK` or `NO`. `main` is the place of the display; step 6 adds another word there, unknown words are refused now.
After `OK` the helper passes the server's video bytes on unchanged. The Companion may send lines: `KEY` (new key frame). Step 5 adds input lines.

**Server arguments** (a fixed list, `ProcessBuilder`, no shell): `app_process / --nice-name=anyleap_mirror com.genymobile.scrcpy.Server 5.0.1 scid=<random> log_level=error tunnel_forward=true audio=false control=true video_codec=h264 video_codec_options=i-frame-interval=1 max_size= max_fps= video_bit_rate= send_dummy_byte=true send_device_meta=false send_stream_meta=false send_frame_meta=true cleanup=false power_on=false clipboard_autosync=false`.

## 4. Sockets

| Socket | Listens | Connects | Closed means |
|---|---|---|---|
| Loopback TCP, one per mirror | helper | Companion | end of the session on both sides |
| `scrcpy_<scid>` video, control | server | helper; each peer's uid must be `shell` | server or helper gone |

A new `MIRROR` replaces a running one. While one runs the helper does not count its hour. `Turn off` ends the server before it takes the right back, also one that is still starting.

## 5. Session, phone and PC

- One `Session` for both ways: a second PC gets `Busy`, retries within 60 s ask nothing, after **Stop** they are refused.
- Question: "Screen request from NAME" with **Show screen** (needs unlock, goes to a receiver, no Android question) and **Decline**. Running: "Screen seen by NAME" with **Stop**, a plain ongoing notification (`LinkService` keeps the process; no `mediaProjection` service), posted again if swiped away.
- No screen wake lock: nothing needs one, as locking ends nothing. CPU and Wi-Fi locks while streaming.
- Server packets (same layout as ours) are read with limits (flags, at most 4 MiB) and go through `PacketWriter` into the pipe: everything after that is SPEC-43.
- **Dropped picture:** Rust `serve_video` knows it. When it is dropping and the PC has caught up it calls `LinkListener::on_video_behind(request)`, at most once a second, again while it still drops → `KEY` → server's reset message.
- **Stream gone while nothing is written** (screen off): new `on_video_lost(request)`, so the server does not run on.
- PC: `screen.rs` chooses; the window asks to tap the notification and names Android's question only on the `Screen` way. No new card.

## 6. Every way it ends

| Way | Noticed by | Session event | PC sees | Server ended by |
|---|---|---|---|---|
| Window closed | `ScreenEnd` | `Ended(pc)` | (closed) | socket close |
| **Stop** | receiver | `Stop` | clean end / refused | socket close |
| **Turn off** | helper | `SystemStopped` | clean end | helper, first |
| Link broken 60 s | `serve_video` | `Broke`, `WaitOver` | retries, then lost | socket close at `Broke` |
| Helper dies | socket end | `SystemStopped` | clean end | its sockets close; next helper sweeps |
| Server dies | helper | `SystemStopped` | clean end | already gone |
| Companion updated | helper (socket end) | (process gone) | broken | helper |
| Phone restarts | — | — | broken | restart; file swept |
| Start fails, never answers (5 s) | helper | `OpenFailed` | failed | helper |

## 7. Tests (failing first; none run here but `cargo fmt`, `tsc`, Vitest)

Rust: shell check command and refusals; `Mirror` numbers, older peers both ways; when a key frame is wanted and how often; PC fallback, retry, window texts. JVM: proof record by uid; word parsing and ranges; server arguments; file written, wrong hash; server silent, in pieces, absurd sizes; each end of §6; two PCs; slow reader; Turn off during the start. Vitest: the window's two "asking" texts.

Only a device can show: §1, loading a 0600 file, the named process, how long a reset takes on a still screen.
