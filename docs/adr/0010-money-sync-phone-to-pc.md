# ADR-0010: Money Sync from the Phone to Its PCs

- **Status:** Accepted (2026-12-23)
- **Deciders:** AnyLeap maintainers
- **Related:** [ADR-0009](0009-companion-primary-phone-hub.md) (item 4), [ADR-0007](0007-dpapi-encrypted-notification-store.md), [SPEC-35](../specs/SPEC-35-android-companion.md), [plan](../superpowers/plans/2026-12-23-spec35-phase3-money.md) (all decisions)

## Context

The phone is the source of truth for Money (ADR-0009). Several PCs keep an encrypted copy, are often away, and already hold rows they read over `adb`. A PC must catch up after any gap, must not count a notification twice, and must not lose a correction the user made.

## Decision

1. **One cursor.** Every new or changed record gets a new sequence number. A PC asks `MoneySince(epoch, seq)`, which also means "everything up to `seq` is stored here". There is no separate acknowledgement. `epoch` changes when the phone starts a new book; the PC then asks from 0 and keeps its older rows.
2. **The cursor is saved in the same file and write as the rows,** so neither can be ahead of the other. The phone saves before it answers.
3. **The phone classifies its rows; a PC stores them as they are.**
4. **A PC row and a phone row of the same notification become one.** The phone's row stays. Links are rewritten and a manual correction on the PC's row is sent to the phone.
5. **Corrections made on a PC apply there at once** and are kept until the phone answers that it took them or does not have the record.
6. **Old PC history stays on that PC.** It is not uploaded to the phone.

Rejected: a separate acknowledgement (two states that can disagree), and matching again on each PC (the dashboards would differ).

## Consequences

- **Positive:** A lost, doubled or late batch does no harm. All PCs show what the phone shows for its rows.
- **Negative:** The whole book is rewritten on each change, on both sides. Rows from apps read by the phone and rows from apps read by a PC cannot be matched with each other. Rows the phone removes by retention stay on a PC until its own retention removes them.
- **Reversibility:** The first connection changes the PC's vault: matching `adb` rows are replaced by the phone's. Going back needs a copy of the vault made before that.
