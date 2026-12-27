# SPEC-41: Money added by hand

Status: Implemented (2026-12-27), not yet in a release; no test with a real phone and PC yet. In v2 since 2026-12-25 (Tama: manual entry goes into the v2 plan). §7 is open. Extends ADR-0010 and SPEC-35 Phase 3.

## 1. Problem

Money knows only what an app's notification says. Cash, a missed notification and an app without rules are not in the totals, and there is no way to add them.

## 2. Goal

The user adds, changes and deletes their own transactions, on the phone and on a PC, also while the two are apart. Both show the same.

Not a goal: accounts and balances, repeating entries, photos of receipts, import of files, changing the amount of a row that came from a notification.

## 3. What the user sees

**Phone.** A button "Add" on the Money screen, also when no Money source is chosen yet. A sheet with: Out or In (Out first), amount with the currency, category with suggestions, note (optional), date and time (now). A tap on such a row opens the same sheet with "Save" and "Delete", below it the choices of how it is counted. After "Delete": "Deleted." with "Undo", which also brings back how the row was counted.

**PC.** A button "Add" in the head of the Money page, for a phone with the Companion, and the same fields in a dialog. A row added by hand has "Edit", with "Delete" in the dialog; a second click confirms it, there is no "Undo". While the phone is away the row counts at once and the existing line for waiting changes says so. With a phone whose Companion is too old the button is there, disabled, with the reason beside it; the same while the phone keeps Money from this PC.

**Currency.** The one the screen shows; in an empty book `IDR`, as the page already assumes. It can be changed in the sheet. Amounts have two decimal places in the store (`scale` 2), like the rows from notifications.

**The amount field**, on both. While it holds only digits and commas it is grouped as one types (`4,850,000`); the cursor stays behind the same digit, and deleting a grouping comma deletes the digit beside it. A comma the user types, followed by at most two digits, is a decimal mark and stays; the grouping commas then give way to it (`1000,50`), so that it can be read. Text with a dot or a space is left alone. On leaving the field, what can be read is shown in the app's form (`4.850.000` becomes `4,850,000`, `32,50` becomes `32.50`); what cannot stays as typed. A number starting with 0 is not grouped. An edited row opens grouped. What is read and saved is unchanged. Both sides test the same cases, `src/lib/amountCases.txt`.

**Rows.** Title is the category as for all rows, the line below says "Added by hand" where others name the app, then the note. The source filter gets "Added by hand". The footer no longer says that cash is not included: "Estimate only, from your apps' notifications and what you add by hand."

## 4. Design

**The row** is a `StoredTransaction` like any other, so totals, filters, retention, encryption and sync need no second path:

| Field | Value |
|---|---|
| `id` | `manual-` and 32 random hex digits, made where the row is made |
| `dedupe_id` | `<device>::<id>::<seconds of the first Put>`, the form every row has: without it a row could not be sent to a phone paired again (`AddMoney`) |
| `package`, `source_id`, `app_label` | `anyleap.manual`, `hand`, `Added by hand` |
| `source_type` | `ewallet`: an unknown kind would make an older PC drop the message. It is an asset source, so a bill can be linked to such a row by hand |
| `manual_classification` | `normal`, which already keeps a row out of the automatic pairing of transfers and bills |
| `note` | new. The phone always sends it for these rows, empty when there is none |

A row is "by hand" when its package is `anyleap.manual`; there is no flag, because a 1.4.0 PC would drop one from its store and the row would stay an ordinary one after the update. `category` is free text in 1.4.0 already. No code removes rows because their app is no longer a Money source, so these rows need no source.

Three places treat them differently from other rows:

- "Automatic" (`Classify` without a class) sets `normal` again, on both sides. Otherwise the row would enter the pairing.
- They are not marked as corrected for having that class.
- `AddMoney` keeps their id instead of making a new one, checks the note, and skips a row whose id the book has or has deleted.

**Changes** are two more kinds of `MoneyOp`, made on the phone and on a PC alike:

- `Put { tx: ManualTx }` with id, direction, amount, currency, category, note and time. It adds the row or replaces the one with this id, so a repeated message changes nothing. It never touches a row that was not added by hand, and it keeps the class the user chose. A `note` that is missing (not empty) leaves the stored one: a PC that stored the row as 1.4.0 does not know the note, and must not erase it with an edit.
- `Remove { tx }` deletes a row added by hand. Any other row is refused.

The phone is the judge and checks every field, whoever sent it: the form of the id, amount from 1 to 10^14 minor units (the limit for rows from a PC), a currency of three capital letters, category up to 64 and note up to 200 characters without control characters, time inside the book's retention and not more than one day ahead. A PC checks the same first, so a refusal is rare. Two edits of one row: the one that reaches the phone last wins, also when it was made earlier on a PC that was away. A new row for a full book (50,000) is refused; it never pushes an old one out.

**Deleting needs a message.** The sync sends only the newest version of each record; a record that is gone is not sent. The book therefore keeps the ids of deleted rows (`removed`, at most 500, oldest out first), and the last message of every sync carries the whole list. A PC drops these rows and any waiting change for them. The list is short and repeating it does no harm, so there is no second counter, and a PC that was too old when the row was deleted catches up with its first sync after its update. A late `Put` for an id in the list is answered `Gone`, and "Undo" adds the same values and class under a new id.

The ceiling: after 500 more deletions an id leaves the list. A PC that was away for all of them keeps the row, and its edit would bring it back. Deleting it there works: the phone answers `Gone`, and the PC removes it.

**PC.** `Put` and `Remove` work like corrections: applied at once, sent when the phone is there, ended by `Ok` or `Gone`. They wait in a list of their own (`pending_rows`), because 1.4.0 cannot read a store with an unknown change in the old one, and that list is sent first. A new row belongs to its phone from the start, and only for that phone can it be edited or deleted. `Remove` of a row that was never sent takes the waiting `Put` with it. An edit replaces a waiting `Put` of the same row. Since rows go first, a waiting `Classify` never arrives before its row. While the phone keeps Money from this PC the queue waits, as it does today. `Gone` for a `Put` removes the row and says "The phone did not accept a transaction you added."

**Versions.** Phone protocol 10. To an older phone a PC offers nothing, also not in the card for older rows (`AddMoney`): it would take them as ordinary rows. An older PC shows the rows as ordinary ones and keeps deleted ones until it is updated. After the update they can be edited there; their note shows up with the next change of the row.

**Money rules per PC** ([ADR-0012](../adr/0012-sharing-per-pc-set-on-the-phone.md)): a PC without the right to Money gets and sends nothing, as for corrections.

## 5. Safety of the stored data

- The stored formats only gain fields with defaults. No existing row is rewritten. A test reads a book and a PC store as 1.4.0 wrote them, saves and compares every old row.
- Nothing is tried on the real book before Tama agrees to it. Before that test the phone's book and the stores of both PCs are backed up.
- Amounts, categories and notes never reach a log.

## 6. Proof

Rust tests for `Put` and `Remove` on both sides, each limit, repeats, order (`Remove` before `Put`, two PCs editing one row), the full book, an old PC and an old phone; a store in which 1.4.0 has saved such rows, opened by the new version (still by hand, note not erased by an edit, deleted rows go); a new pairing that gets the rows back through `AddMoney`; "Automatic" next to a matching row; `Classify` and edit both waiting; a sync test with phone and PC through the real message loop; screen tests on both sides; an emulator for the Android sheet, with large text and a screen reader's descriptions.

## 7. Decisions

1. **A note** besides the category. Proposed: yes, one line.
2. **No account to choose**: every row is "Added by hand", also one for a bank whose notification was missed. Proposed: yes; the totals are right without it.
3. **No warning about doubles**: if a notification for the same payment arrives later, both count until one is deleted or left out. Proposed: accept for v2.
4. **They age out like all rows**: with "keep for 1 year" a row typed in by hand goes after a year too. Proposed: yes, one rule for the whole book.
