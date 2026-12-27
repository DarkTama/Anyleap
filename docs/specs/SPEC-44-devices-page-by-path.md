# SPEC-44: The Devices page by what works now

Status: Implemented (2026-12-27), not in a release. Mockup accepted by the maintainer. Not yet tried with a real phone.

## 1. Problem

A phone reaches this PC over two paths: the Companion link and `adb` debugging. The Devices page was built for `adb` and got the Companion's cards on top. With debugging off it still shows large cards for Flex, Mirror and High fidelity that cannot start, a **Connect** button for the old `adb` address, the address itself, and the camera's start button a screen further down. A phone without a saved `adb` entry gets a different page altogether.

## 2. Goal

One page for every phone. It says which path is connected, offers what can start now, and names in one place what is missing for the rest. Nothing the page can do today is lost.

## 3. The page

Top to bottom, for the selected phone:

1. **Header**: name (nickname first), Android version, battery; when neither path is connected, "Last seen {time}" if the time is known, else "Not connected" without a time; **Open Phone** while either path is connected. A running session shows here with **Stop**.
2. **Two path cards**, side by side, below each other in a narrow window:
   - **Companion**: state with latency; what it brings. Not connected: what to do; **Remove** the pairing as today.
   - **Debugging**: "Wireless", "USB", "USB and wireless", "Off" (the Companion says it is off) or "Not connected"; what it adds. Behind **More**: address, **Reconnect**, **Disconnect**, **Troubleshoot**, **Forget**.
3. **Ready to use**: only what can start now (§4), one card each with one button. The first one is the primary button.
4. **Needs debugging** or **Needs the Companion**: one row that names what is missing, with one button.
5. **Recent activity**: the last three entries of this phone, a mark for failures, **See all** opens today's list.

Opening Camera, or the settings of Mirror and Flex (size, DPI, taskbar, screen off, touches), shows them in place below the cards; the page keeps the choice as today.

Questions and warnings stay above the path cards: "Is this the same phone", an unknown debugger, "pair again".

## 4. What is offered

| Path | Ready to use, in this order |
|---|---|
| Debugging, with or without the Companion | Mirror, Flex, High fidelity, Camera, Audio only |
| Companion only | Show screen (view only), Camera |
| None | nothing; **Try now** |

- Companion only: one row "Mirror with control, Flex, High fidelity, Audio only" with **Show how** (the steps on the phone; the wireless pairing dialog when this PC was never paired for debugging).
- Debugging only: one row "Messages, notifications, Money, gallery" with **Install Companion** (today's install card), or "Open the Companion on the phone" when it is installed.
- An older Companion that lacks the camera or the screen: that card says "Update the Companion on the phone" and has no start button.
- A saved phone that `adb` can probably reach but is not connected to is not "ready". **Try now** and **Reconnect** connect it.
- A running session keeps its card and its **Stop** when its path drops for a moment.

The choice is one pure function of the device entry, tested with every row above.

## 5. The list on the left

One row per phone: name with its rename button, one chip per connected path, "Offline" when none, battery. "Reconnecting" and "Pair again" as today. No address, no button for a path that is not there. Open link and call, shown today with debugging, move to **More** of the Debugging card. **Add a phone** below.

## 6. Kept

Selecting a phone, nicknames, automatic reconnect and its messages, start of a saved phone with one reconnect, session stop, camera start from the list and the command palette, all mode settings, Connection Doctor, activity with its failure count, the empty state with **Pair** and rescan. No change in Rust, on the wire or in stored settings, except a value that no longer has a reader.

## 7. Wording and form

Plain words: "Debugging" with "Wireless debugging" where the phone says so; no codec names, no "virtualization profile", no `TARGET`/`CONTAINER` line. Ink & Gold tokens only. Every state readable without colour, by keyboard and at 150 % text size.

## 8. Not part of this

The Phone tab, Settings, the mirror and camera themselves. Flex and mirror with control without `adb`.

## 9. As built

- Mirror and Flex cards carry a **Settings** button; the Camera card opens and closes Camera Studio.
- "Last seen" is the time of the phone's last overview. It is kept while AnyLeap runs; after a restart the header says "Not connected".
- The view-only screen has no **Stop** on the page: its window has one.
- While "Is this the same phone" is open there is no **Show screen** card and no "Needs debugging" row.
