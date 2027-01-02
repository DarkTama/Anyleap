# ADR-0016: A Helper with Shell Rights on the Phone

- **Status:** Accepted (2026-12-27)
- **Deciders:** AnyLeap maintainers
- **Related:** [ADR-0009](0009-companion-primary-phone-hub.md), [ADR-0012](0012-sharing-per-pc-set-on-the-phone.md), [SPEC-45](../specs/SPEC-45-phone-helper-and-control.md)

## Context

Control, the phone's whole sound and Flex need the rights of Android's `shell` user. So far a PC gets them through `adb`, which needs a cable or Wireless Debugging, set up again on each PC.

## Decision

1. **The phone starts a helper with these rights itself,** by pairing the Companion with the phone's own Wireless Debugging once.
2. **The helper takes a fixed list of commands** and no shell line. PCs never talk to it: the Companion checks and passes on.
3. **It runs the mirror server AnyLeap already bundles** instead of an own capture and input stack. The seam between helper and server stays small, so the server can be replaced.
4. **Off at first,** as a whole and for each PC.

Rejected: an accessibility service for input (no whole sound, no Flex, and a right that is misused often); an own capture stack now (much code per Android version); a general shell for the PC (a paired PC would own the phone).

## Consequences

- **Positive:** One setup on the phone serves every PC; no `adb` on the PC.
- **Negative:** A process with wide rights runs on the phone. Debugging has to be on for it to start, which some banking apps refuse. Android 11 or newer.
- **Reversibility:** Easy: **Turn off** ends it and takes its rights back; `adb` and Show screen stay.
