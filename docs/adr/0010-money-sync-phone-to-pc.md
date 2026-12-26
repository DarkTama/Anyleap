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
6. **Older PC rows go to the phone on a click (2026-12-25).** A PC may hold rows of a phone that it read over `adb` before the phone's book began, so two PCs showed different totals. Once that phone is connected (protocol 9), its rules allow Money for the PC and the first sync is over, the Money page offers **Add to the phone**. Nothing is sent by itself and nothing is removed on the PC; the phone's version replaces the PC's copy through item 4, and every PC gets the rows through the normal sync. This replaces "Old PC history stays on that PC."
   - `AddMoney { id, records }` is answered by `ActionResult`. `Ok` means every acceptable record of the message is in the book; a book without room answers `Failed` and takes none of it, so an import never pushes out a row the phone has.
   - Every record is input from a peer. One function in `anyleap-proto` (`money::import::importable`) checks shape, limits and the phone's retention; the PC uses it to count, the phone to enforce. The phone computes the id itself from its own name, the notification key and time, and drops every link between records; a bill linked by hand arrives locked and unmatched until the PC sends the link again as a correction.
   - A record the book has (same identity and figures) is skipped, so repeating, interrupting or sending from two PCs counts nothing twice. The book remembers which rows came this way.
7. **The phone is the gate for its Money (2026-12-25).** The user chooses the sources on the phone, pairs the PC and leaves its Money switch on ([ADR-0012](0012-sharing-per-pc-set-on-the-phone.md)); that is enough. The phone's retention and large-income limits apply to its rows. The PC keeps the phone's Money, encrypted, whatever its own `historyEnabled` switch says. That switch covers only notification history and the Money this PC reads from notifications itself; rows of that kind stay hidden while it is off. This replaces the rule in SPEC-33 that nothing at all is stored while the switch is off.

8. **Deleted rows are named, not sent (SPEC-41, 2026-12-27).** A user can delete a transaction they added by hand, and the cursor of item 1 cannot say that a record is gone. The book keeps the ids of deleted rows (at most 500, oldest out first), and the last message of every sync carries the whole list; a PC drops those rows and what waits for them. Repeating the list does no harm, so it needs no cursor, and a PC that was too old for it catches up after its update. A late change of a deleted row is answered `Gone`. The ceiling: after 500 more deletions an id leaves the list, and a PC that missed all of them keeps the row until it is deleted there too.

Rejected: a separate acknowledgement (two states that can disagree), matching again on each PC (the dashboards would differ), asking for the same setup again on every PC, and keeping the phone's Money in memory only while the switch is off (nothing to see offline, and a full transfer on every connection).

## Consequences

- **Positive:** A lost, doubled or late batch does no harm. All PCs show what the phone shows for its rows.
- **Negative:** The whole book is rewritten on each change, on both sides. Rows from apps read by the phone and rows from apps read by a PC cannot be matched with each other. Rows the phone removes by retention stay on a PC until its own retention removes them.
- **Negative:** A paired PC keeps the phone's Money even where the user had switched saving off. To stop it, turn off Money for that PC on the phone, remove the sources, or unpair it; **Delete all** removes what is stored.
- **Negative (item 6):** A card or account key is salted per device, so the added rows keep the PC's key and one card can appear twice on the phone (nothing is lost; the PC's name for it is sent as a correction). The PC judges with its own clock and its last copy of the phone's retention, so a row right at the boundary can be skipped by the phone and still be marked as sent. Rows added this way cannot be removed from the phone except by retention.
- **Reversibility:** The first connection changes the PC's vault: matching `adb` rows are replaced by the phone's. Going back needs a copy of the vault made before that.
