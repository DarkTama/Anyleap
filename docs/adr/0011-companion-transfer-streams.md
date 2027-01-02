# ADR-0011: One Stream per Transfer between Phone and PC

- **Status:** Accepted (2026-12-23)
- **Deciders:** AnyLeap maintainers
- **Related:** [ADR-0003](0003-quic-transport-for-computer-link.md), [ADR-0008](0008-android-companion-shared-rust-proto.md), [ADR-0009](0009-companion-primary-phone-hub.md), [SPEC-35](../specs/SPEC-35-android-companion.md), [plan](../superpowers/plans/2026-12-23-spec35-phase4-media-sharing.md) (all decisions)

## Context

Files, shared text, the photo list, thumbnails and app icons have to pass between a phone and its PCs without `adb`. Notifications and Money use the same connection and must not wait behind a large video. On Android, a shared file can be opened only while the receiving screen lives, and the user decides which photos may be seen at all.

## Decision

1. **Every transfer is its own bidirectional QUIC stream** (protocol 7): one JSON head, the raw bytes, one JSON answer. The control stream carries no file bytes. A peer below version 7 is never sent such a stream.
2. **Transfer streams have a lower priority** than the control stream, and at most 8 are open per connection, counted over both directions.
3. **The answer comes after the file is in its final place,** not after the last byte. Until then it is a hidden partial file on the PC and a pending entry on the phone. A cut transfer leaves nothing visible.
4. **The phone serves media only by an id** that it looks up in what the user allows at that moment. No request holds a path. The choice is Off (the default), all photos and videos, or only the ones picked, and it counts for every paired PC.
5. **The phone tells its PCs when the allowed set changes,** also when the mode stays the same. A PC then asks for the list again and drops what is gone from its cache too.
6. **Android opens files, Rust copies them.** The app passes a file descriptor; ownership goes with it.

7. **A camera stream is such a stream without an end** (protocol 11, SPEC-42): the phone's answer is a `Bytes` body with no size, holding packets `[pts_flags u64][size u32][H.264]`, at priority 0. The PC keeps its half open and writes back the time stamp of the newest picture it has read; the phone drops pictures, never the codec configuration, while the PC is too far behind. It counts as one of the 8 streams.
8. **A screen stream is the same** (protocol 12, SPEC-43), from `FromPc::Screen`. It has no time limit on silence: a phone with its screen off sends nothing. The PC writes its receipt when the window's decoder has taken a picture, not when Rust has read it.

Rejected: file bytes on the control stream (a video would hold up notifications), a separate connection for transfers (a second handshake and trust check), and paths in requests (the phone would have to judge paths).

## Consequences

- **Positive:** A stalled or cancelled transfer does not touch the others. Android blanks the camera's location (Exif GPS, the MP4 location atom) because originals are read through the media store without the extra permission; measured on emulators: Android 11, 14 and 16 with all photos allowed, Android 14 and 16 with picked photos.
- **Negative:** Location stored as XMP, as some editing programs and drones do, is not blanked by Android and reaches the PC. On Android 11 (and probably 10, not measured) photos picked one by one come from the system file picker, which does not blank Exif GPS either; an MP4 picked there arrived without it. A transfer that is cut starts again from the beginning. Nothing is queued for a PC that is away. The camera's pictures are on a reliable stream, so lost packets delay what follows; dropping at the phone limits the pictures that wait, not the time (SPEC-42 §4.3). The whole photo list is sent when it changed.
- **Reversibility:** The stream format is part of protocol 7; changing it needs a new version once a release carries it.
