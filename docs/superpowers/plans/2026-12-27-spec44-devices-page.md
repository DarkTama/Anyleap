# SPEC-44 Devices page Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: superpowers:executing-plans.

**Goal:** One Devices page for every phone: connected paths, what can start now, and the one thing that is missing.

**Architecture:** `deviceOffers` is the only place that decides what is shown. `StudioDeck` resolves the selected phone, asks it, and hands the result to small view components. State comes from the existing stores.

**Tech Stack:** React, zustand, Tailwind tokens, Vitest (jsdom, `act`).

**Spec:** `docs/specs/SPEC-44-devices-page-by-path.md`

## Global Constraints

- Desktop UI only; no Rust, Kotlin, wire or stored-setting change. No new timer or poll. No new colour, font or dependency.
- Every control works or is absent. Plain words: "Debugging", "Wireless debugging"; no codec names.
- Window 760 to wide, 900 px, 150 %. Keyboard, focus, `aria` names, states readable without colour.

## Review Focus

- Link question open: no Show screen, no "Needs debugging" row (adb may well be that phone).
- A display session whose mode is unknown (window reloaded) shows on Mirror.
- A camera session under the old serial after the path changed still shows Stop.
- A phone never seen over adb has activity entries (stand-in id).
- Audio that ends by itself while on Devices.

### Task 1: `src/lib/deviceOffers.ts`

**Produces:**
```ts
type CardId = "mirror" | "flex" | "hifi" | "screen" | "camera" | "audio";
type Running = "mirror" | "flex" | "hifi" | "camera" | "audio";
interface PhoneEntry { device: DeviceInfo | null; saved: SavedDevice | null; running: Running[] }
interface PhoneOffers {
  companion: "connected" | "offline" | "none";
  debugging: "USB" | "Wireless" | "USB and wireless" | "Off" | "Not connected";
  adb: boolean;
  openPhone: boolean;
  ready: { id: CardId; state: "start" | "running" | "update" }[];
  missing: "debugging" | "companion" | "try" | null;
  neverPaired: boolean; // this PC was never paired with this phone's debugging
}
function deviceOffers(entry: PhoneEntry): PhoneOffers
function runningOn(entry, sessions, sessionModes, audioPlaying: boolean): { kind: Running; sessionId: string | null }[]
```
- [ ] Tests first (`deviceOffers.test.ts`): one per row of §4 and per bullet, plus the review-focus lines it owns. Red, implement, green.

### Task 2: views and page

- `components/phone/useAudioOnly.ts`: `useAudioOnly(serial, onError) -> { playing, busy, toggle }`, `usePhoneAudioListener()` (mounted in `App`, removed from `PhoneView`); `OverviewView` uses the hook.
- `components/deck/launch.ts`: `launchDisplay(mode, serial, saved)`: set mode, reconnect a saved phone that is away, start, one reconnect and retry, activity entries.
- Store: `openPanel: "mirror" | "flex" | "camera" | null` (memory only) with `openModePanel(panel)`, which also makes it the chosen mode.
- `deck/PhoneHeader.tsx`, `deck/PathCards.tsx` (warnings, Companion, Debugging with More), `deck/ReadyCards.tsx` (cards, missing row, mode settings), `deck/RecentActivity.tsx`, `deck/StudioDeck.tsx`.
- `deck/DeviceRack.tsx`, `deck/rack/DeviceListItem.tsx`: chips per path, one button where something can start or stop.
- `StudioMode` becomes `MirrorMode` from `lib/modeSettings`.
- [ ] Component tests (`deck/__tests__/DevicesPage.test.tsx`): four states, running session, link question, unknown debugger, pair again, older Companion, never paired, modes untouched by switching. Red, implement, green. Commit.

### Task 3: removal

- [ ] `LaunchMatrix`, `DeviceHeroCard`, `CompanionStatus`, `rack/DeviceConnectionControls`, `rack/PairingEntryCard`, `ActivityTabPanel`, `TransportChip`/`StatusChip`, `DevicesTab`, `DeviceRow`: grep for each, delete with its tests. `npm test`, `npm run build`.

### Task 4: look at it, documents

- [ ] Pictures with fake data in headless Edge; SPEC-44 status, README, CONTEXT, tracker, QUEUE, checklist section O. All five gates.
