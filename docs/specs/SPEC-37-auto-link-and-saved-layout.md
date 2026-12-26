# SPEC-37: Automatic link to a known PC, and a screen layout that is kept

Status: Implemented (two-PC check passed 2026-12-25), shipped in v1.4.0. Since SPEC-38 the link and the layouts are run by Rust and stored in `kvm_prefs.json`, not in the window's `localStorage`

## Problem
1. The exact position of the Linked PC's monitors is lost on every new link and every restart: only the side is saved (`anyleap_kvm_placement`, one value for all PCs), and `connectPeer` computes a side preset again.
2. After every start of AnyLeap the user has to open Computers and click Link.

## Saved layout
- The Main PC saves, per Linked PC, the exact `remote_origin` and side the user chose (end of a valid drag, or a click on a preset). Automatic changes never write.
- Key: the real `computer_id` of the peer from the status after connecting (a link by typed IP starts with a made-up id) plus the monitor signature of both PCs. One PC can have several entries, so going back to an earlier set of monitors brings back its layout. At most 8 per PC, the oldest-used goes first.
- Used when a link is made and when the monitors of either PC change during a link. An entry is applied only if both signatures match, no monitors overlap and there is at least one seam. Otherwise: the present side preset, the saved entries stay as they are, and the present notice about changed displays.
- The notice "Display layout changed … reset to …" is not shown when a saved layout was applied.
- Unlink, a lost link and a restart do not remove entries. Forget removes the entries of that PC.
- Unreadable or partly invalid stored data is ignored entry by entry, never a crash.

## Automatic link
- One checkbox per paired PC, "Link automatically", off by default, kept on the PC that links (the Main PC). Shown on the PC's card under Nearby Computers when it is paired, and on the status card while linked as Main PC. Forget clears it.
- Runs in the main window whichever view is open, from the start of the app. It starts a link only when: this PC has no link in either direction, no link is being made by hand, the PC is discovered now, its beacon id equals a paired `computer_id`, and its checkbox is on. It dials the address in the beacon. Trust comes only from the pinned certificate, as today, and the `computer_id` in the answer must be the expected one, else the link is closed.
- It uses the same code path as the Link button, so the saved layout applies. It never opens the pairing window, never changes the view, never brings the window to the front.
- Several enabled PCs at once: the one linked most recently first.
- Both PCs have it on for each other: the PC with the greater `computer_id` waits 5 s longer and checks again before dialling.
- Failed try: 5 s, doubling to 60 s; back to 5 s when the PC disappears from discovery and comes back. "Not paired" or "identity changed": no more automatic tries for that PC until the app restarts or a link by hand works, with one line on that PC's card. Other failures of automatic tries are silent (debug log only).
- Unlink stays unlinked: after Unlink on this PC, or an Unlink sent by the other PC, no automatic tries for that PC until AnyLeap restarts here or the user clicks Link. A link that just breaks (other PC restarted, asleep, network gone) is made again.
- If the user links by hand, that link wins over a try under way.

## Not included
Waking a sleeping PC; linking over anything but LAN discovery; more than one Linked PC at once.
