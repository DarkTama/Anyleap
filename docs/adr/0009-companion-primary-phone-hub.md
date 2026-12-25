# ADR-0009: Companion-Primary Phone Hub

- **Status:** Accepted (2026-12-04); cutover implemented 2026-12-24 on the integration branch, not yet released
- **Deciders:** AnyLeap maintainers
- **Related:** [ADR-0008](0008-android-companion-shared-rust-proto.md) (partially superseded), [ADR-0007](0007-dpapi-encrypted-notification-store.md), [SPEC-35](../specs/SPEC-35-android-companion.md), [design](../superpowers/specs/2026-12-04-spec35-companion-primary-design.md)

## Context

Phone Hub works by polling the phone over `adb`. It depends on Wireless Debugging, which many ROMs switch off after a reboot or network change; notifications dismissed while the phone is away are lost; and nothing can be replied to. ADR-0008 kept zero-install `adb` as the default with an optional Companion on top. The maintainer decided on 2026-12-03/04 that Phone Hub should instead run entirely through the Companion once it ships.

## Decision

1. **Companion-primary:** Phone Hub runs through AnyLeap Companion. `adb`/`scrcpy` stays for Mirror, Flex, Audio only, Camera Studio and installing the Companion. It may also end Do Not Disturb the user turned on or a schedule that is running (for that window only; the schedule stays on), and only while it is already connected: Android does not let the Companion do that. (Exception added 2026-12-23.)
2. **The phone dials the PCs.** PCs announce themselves on the LAN. Rejected: PCs dialing the phone (a listening socket on the phone, changing IP, battery) and a cloud relay (server, cost, data leaving the LAN).
3. **The phone owns the settings** about what leaves it, with one per-PC "may manage settings" switch, off by default. Since 2026-12-25 also which PC gets notifications, Money and photos, and how long PCs keep notification history ([ADR-0012](0012-sharing-per-pc-set-on-the-phone.md)).
4. **The phone is the Money source of truth;** PCs sync from it.
5. **One Play-compliant build.**
6. **The `adb` Phone Hub paths are removed at cutover,** in the release where the Companion debuts, with no transition release.

## Consequences

- **Positive:** The phone stays reachable without Wireless Debugging; notifications arrive in real time with reply and dismiss; one place decides what leaves the phone; one Phone Hub path to maintain after cutover.
- **Negative:** Users without the Companion lose Phone Hub. Files browsing and the Wi-Fi/Bluetooth toggles go away. The desktop needs a second QUIC server and trust store, and phone–`adb` identity linking.
- **Reversibility:** Until cutover, `main` is unchanged and the decision can be dropped with the integration branch. After the release, restoring `adb` Phone Hub means reviving removed code and reconciling Money history now owned by the phone.
