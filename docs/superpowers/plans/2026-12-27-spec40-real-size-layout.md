# SPEC-40: Screens at Their Real Size, Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: executing-plans. Steps use checkbox (`- [ ]`) syntax. One commit per task.

**Goal:** The cursor crosses between two PCs at the same physical height, and the layout canvas shows the screens at their real size.

**Architecture:** One pure function turns the monitors of both PCs into rectangles of one layout, in tenths of a millimetre when every size is known, else in pixels. The existing rectangle code runs on those. A seam carries its pixel range on both monitors, so everything at runtime (hooks, receiver, drag strips) stays in pixels and never sees the unit.

**Tech Stack:** Rust (`windows` registry and GDI features, both enabled), React, one shared JSON fixture.

**Spec:** `docs/specs/SPEC-40-real-size-layout.md`

## Global Constraints

- Without a size on any monitor every result is the same as before, number for number. All existing SPEC-24, 37 and 38 tests pass unchanged, apart from new struct fields in their literals.
- Wire: new fields only, `#[serde(default, skip_serializing_if = "Option::is_none")]`. An older peer sends no size, so the link uses pixels.
- An origin is never used without its unit. No rounding step may open a gap or an overlap between monitors that touch.
- The hook thread does nothing new: no registry, no layout computation, no allocation beyond today's.
- AnyLeap is running on this machine. Tests move no cursor, install no hook and use no live port.
- No new dependency, no third-party product names. CI uses clippy 1.101.

## Review Focus

- A portrait monitor whose display data gives the sizes of its landscape position.
- A display that reports 0 x 0, only centimetres, or nonsense (a TV that claims 160 x 90 mm on 3840 x 2160).
- A size appears or disappears during a link (a dock, a driver): the origin of the other unit must not be used as it is.
- A saved 1.4.0 layout with a seam on a second monitor, not on the primary.
- The cursor goes out above the shorter screen, comes in at its upper end and goes straight back: it must not bounce, and the corner dead zone must still hold at the corners of the monitor.

---

### Task 1: Sizes and the desk layout

**Files:** `kvm/monitors.rs`, new `kvm/desk.rs`, `kvm/protocol.rs` (nothing but test literals), `src/types/kvm.ts`, `topologyLayout.ts`, new fixture `src-tauri/tests/fixtures/kvm_desk_cases.json`.

**Produces:**
```rust
pub struct MonitorDisplay { .., pub mm: Option<[i32; 2]> }              // monitors.rs
fn size_from_edid(edid: &[u8]) -> Option<[i32; 2]>;                       // first detailed timing, else cm fields
fn plausible(mm: [i32; 2], px: [i32; 2]) -> Option<[i32; 2]>;             // 100..=3000, shape within 10 %, swapped if only that fits
pub enum Unit { Px, Desk }                                                // desk.rs, "px" | "desk", default Px
pub struct Layout { pub unit: Unit, pub main: Vec<MonitorDisplay>, pub linked: Vec<MonitorDisplay> } // same ids and order, rectangles in the unit
pub fn layout(main: &[MonitorDisplay], linked: &[MonitorDisplay]) -> Layout;
```
```ts
export function deskLayout(main: MonitorDisplay[], linked: MonitorDisplay[]): { unit: "px" | "desk"; main: MonitorDisplay[]; linked: MonitorDisplay[] };
```
- EDID: monitor device path from `EnumDisplayDevicesW` with `EDD_GET_DEVICE_INTERFACE_NAME`, then `EDID` under `SYSTEM\CurrentControlSet\Enum\DISPLAY\<model>\<instance>\Device Parameters`. Kept per device path; `get_local_monitors` reads the registry again only for a monitor it has not seen or whose resolution changed. Two mirrored displays on one source: no size.
- Rules of §3 "Desk layout" for the placement. Rounding: a touching edge takes the neighbour's coordinate, it is not computed again. Two touching neighbours that disagree: the first placed one counts (order: breadth first from the primary, in list order), then the overlap check decides.
- `monitors_changed`, `layout_changed`: a changed size is a change.
- [ ] Failing tests: EDID bytes (302 x 188 needs the high bits; only cm; zeros; too short); `plausible` with every line of Review Focus; desk layout for one monitor, two of equal density, different density side by side and stacked, portrait beside landscape, corner only, one size missing on either PC, overlap after placing. The fixture is read by a Rust and a Vitest test.
- [ ] Implement. Commit.

### Task 2: Seams that carry both ranges

**Files:** `kvm/input_logic.rs`, `kvm/protocol.rs`, `kvm/hooks.rs`, `kvm/dragdrop.rs`, `kvm/commands.rs` (calls only)

**Produces:**
```rust
pub struct Seam { .., pub start: i32, pub end: i32,          // Main pixels, as today
                  pub linked_start: i32, pub linked_end: i32, // Linked PC pixels
                  pub open: Option<[i32; 2]> }                // Main pixels let through beyond the seam; None: only start..end
pub struct LinkedSeam { .., pub main_start: Option<i32>, pub main_end: Option<i32>, // local pixels on the main monitor
                        pub open: Option<[i32; 2]> }
pub fn desk_seams(main: &[MonitorDisplay], linked: &[MonitorDisplay], origin: Point, unit: Unit) -> Vec<Seam>;
fn carry(pos: i32, from: (i32, i32), to: (i32, i32)) -> i32;  // proportional, clamped to `to`, ends exclusive
```
- `compute_seams` stays the rectangle function. `desk_seams` runs it on the layout and turns the ranges into pixels of each monitor; in `Px` its result equals today's. If the origin's unit is not the layout's, it returns no seams (the caller converts first, Task 3).
- `open` (Desk only): the monitor's edge is shared out among its seams on that side, each position going to the nearest seam; parts where another monitor of the same PC touches that edge are left out. A position in `open` but outside `start..end` enters at the nearest end. If what is left out splits an edge, `open` is the connected part that holds the seam.
- `detect_controller_edge_seams` and `receiver_step_with_seams` use `carry` and `open`; both lose their need for the origin except for `relative_y`, which is computed from the pixel position reached on the Linked PC, so it needs no origin either. The dead zone applies to the ends of `open` that are corners of the monitor, and to the seam's ends when `open` is none.
- `compute_linked_seams` fills the new fields in Desk only. Drag strips cover `open` when there is one.
- [ ] Failing tests: the numbers of the spec's §5 (monitor 1920x1080 at 530x290 mm, laptop 1920x1200 at 302x188 mm, laptop top 102 mm lower: out at 216 mm, in at 114 mm, back at 216 mm, each within one pixel); there and back over a whole edge, both directions; `open` above and below a short screen, with two Linked monitors and a gap between them, with another Main monitor beside; no bounce after the entry at an end; dead zone; a packet without the new fields; strips.
- [ ] Implement. Commit.

### Task 3: The unit beside every origin

**Files:** `kvm/protocol.rs` (`TopologyConfig.origin_unit`), `kvm/prefs.rs` (`SavedLayout.unit`), `kvm/layouts.rs`, `kvm/input_logic.rs`, `kvm/link_engine.rs`, `kvm/commands.rs`, `kvm/hooks.rs`, `src/types/kvm.ts`, `src/stores/kvmStore.ts`

**Produces:**
```rust
pub struct Placed { pub origin: Point, pub unit: Unit }
fn convert(main: &[MonitorDisplay], linked: &[MonitorDisplay], from: Placed, side: Edge) -> Placed; // to the unit of layout(main, linked)
```
- `convert`: the middle of the longest seam, in pixels of each monitor, gives one point on each screen edge; the new origin makes these two points meet on the same side. If that is not a valid placement: `snap_remote_origin` with the size of the Main layout as threshold, else the preset on `side`. Works in both directions.
- Go through every site and list each in the report with what was done: `resolve_remote_origin`, `derive_remote_origin_from_link` (its offsets are pixels: convert after), `preset_remote_origin`, `handle_monitor_change_fallback`, the topology preparation and `caller_fits`, `apply_controller_topology`, the connect path that repairs an origin, the two places that clear the origin, the start of the hooks in `HookController`, the function in `link_engine.rs` that builds the `TopologyConfig` of a new link (also `bounds`) and `set_layout`, `layouts::remember` and `choose`.
- The key of a Desk entry has the sizes (`…@302x188`); that of a pixel entry is as today. `choose`: a Desk entry for these monitors, else a pixel entry converted and stored as a Desk entry, else the preset. The pixel entry stays. An unknown unit in the file drops that entry only.
- [ ] Failing tests: `convert` for four sides, a seam on a second monitor, an invalid result, there and back; `choose` in each order; a size that appears and one that disappears during a link; carry-over from the 1.4.0 values.
- [ ] Implement. Commit.

### Task 4: Canvas, documents

**Files:** `TopologyCanvas.tsx`, `topologyLayout.ts`, their tests, docs

- The canvas draws `deskLayout`, drags and snaps in its unit and sends `origin_unit`. The label keeps the resolution in pixels, with the diagonal behind it when known (`1920×1080 · 24"`, rounded to half an inch, no `.0`). Dead zone marks are at the ends of the open edge.
- One line under the heading: `Place the screens as they stand on your desk.` With a missing size: `One screen does not report its size, so the layout uses pixels.` With an older version on the other PC: the same line, since the reason is the same for the user.
- [ ] Failing tests: the smaller screen is drawn smaller; label; both lines; a drag sends the unit and the origin.
- [ ] Documents: spec status, SPEC-24 (a pointer to SPEC-40 where it says pixels), `CONTEXT.md` (Desk layout, Seam), `docs/PLAN.md`, `docs/BACKLOG.md` (remove the finding, add: size by hand), `docs/QUEUE.md`, an ADR `0015-desk-layout-in-millimetres.md`, `README.md` one line.
- [ ] All gates of `AGENTS.md` §2 plus `cargo test --workspace --locked`. Commit.

## Not provable here

The feel on two PCs, the portrait monitor's real display data, dragging a file across a stretched seam. They go on the list for the final test.
