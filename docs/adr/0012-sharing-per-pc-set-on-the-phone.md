# ADR-0012: Sharing per PC, Set on the Phone

- **Status:** Accepted (2026-12-25)
- **Deciders:** AnyLeap maintainers
- **Related:** [ADR-0009](0009-companion-primary-phone-hub.md) (extends item 3), [ADR-0010](0010-money-sync-phone-to-pc.md) (item 7), [ADR-0007](0007-dpapi-encrypted-notification-store.md), [plan](../superpowers/plans/2026-12-25-spec35-per-pc-sharing.md)

## Context

Every paired PC received everything the phone shared, and each PC decided alone what it kept. A second PC therefore asked for a Money setup that already existed on the phone, and there was no way to give one PC less than another except unpairing it.

## Decision

1. **The phone decides which PC gets what.** Notifications (and the Messages made from them), Money and Photos each have a switch per PC. Which apps, sources and photos are shared stays one list for all PCs.
2. **The phone enforces it, in the shared Rust core, at the moment of sending.** Until the app has said what a PC may have, that PC gets none of the three.
3. **A new pairing asks,** with Notifications and Money pre-set on, Photos and "may manage settings" off. Nothing of the three is sent before the answer. PCs paired before this change keep all three.
4. **Notification history on PCs is one setting on the phone:** each PC decides (default), off, 7, 30 or 90 days. It governs only what is saved because of it; what a PC saved under its own settings is not pruned, pushed out or hidden by it.
   "Off" also stops what the PC would save under its own settings for that phone. "Delete all" on the PC removes the entries, not the phone's setting.
5. **The PC is told** with `DataRules` (protocol 8), so an empty page can say why it is empty. It asks a protocol 8 phone for Money only once the rules allow it.

Turning a switch off stops new data. It does not delete what a PC already stored.

Rejected: separate app, source and photo lists per PC (many screens, little gain); switches for Overview, Do Not Disturb and files (little to protect, or already an action of the user); filtering on the PC (data would have left the phone).

## Consequences

- **Positive:** One place to set things up; a fresh PC works without setup; photos can stay off a shared PC.
- **Negative:** A PC cannot refuse to keep Money while the phone's switch for it is on. An older PC gets nothing for what is off but cannot say why.
- **Reversibility:** Easy while the message is optional; the switches live in the phone's list of PCs.
