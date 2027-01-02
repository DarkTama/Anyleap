# SPEC-40: Screens at their real size

Status: Implemented (2026-12-27), not released; the checks on two PCs (§5) are open. §6 was built as proposed. Extends SPEC-24.

## 1. Problem

The cursor crosses between two PCs at the same pixel. Pixels differ in size: a 1920x1200 laptop screen of 302x188 mm beside a 1920x1080 monitor of 530x290 mm. A cursor that leaves the monitor 216 mm below its top comes out 126 mm below the top of the laptop screen when the upper edges are aligned in the layout. Moving the laptop in the layout shifts this, but cannot repair it: 100 mm on the monitor are 58 mm on the laptop, so it fits at one height only. The canvas draws the small laptop screen larger than the monitor.

## 2. Goal

The cursor comes out where a straight line across the desk would lead. The canvas shows the screens at their real size, and the user puts them as they stand on the desk.

Not a goal: the movement between two monitors of one PC, which is Windows' own; the speed of the pointer; a size typed in by hand (§6.3).

## 3. Design

**Size.** Each monitor reports its width and height in millimetres: `mm: Option<[i32; 2]>` on `MonitorDisplay`, left out when unknown, so an older version ignores it. It comes from the display's own data (EDID, which Windows keeps in the registry under the monitor's device path): the image size of the first detailed timing, else the size in centimetres. `GetDeviceCaps` gave the same numbers on one laptop (302x188), but it is not used: it always answers, and what it says for a display without such data is not known. No data means no size. The result is kept per monitor and read again only when the monitors change, since the list is asked for every 2 s. The size counts only when it is plausible: both sides between 100 and 3000 mm, and the shape within 10 % of the shape in pixels. If it fits only with the sides swapped (a rotated monitor), they are swapped.

**Desk layout.** One pure function turns the monitors of both PCs into rectangles in tenths of a millimetre:

- The primary monitor starts at 0,0. A monitor that touches a placed one in pixels touches it on the same side again, with the middle of the shared edge in the same place on both. Monitors that touch only at a corner touch at that corner.
- If any monitor of either PC has no size, or two monitors of one PC would overlap, there is no desk layout: both PCs use pixels, exactly as in 1.4.0. So a link with an older version behaves as before.

Everything SPEC-24 computes from rectangles (seams, overlap, snapping, presets, the side) then runs on the desk rectangles without a change. `TopologyConfig` says the unit beside `remote_origin` (`origin_unit`, `px` when missing), and `SavedLayout` does the same. An origin whose unit is not that of the layout in use is never used as it is: it is converted as under "Saved layouts". A change of a size counts as a monitor change.

**Crossing.** A seam keeps its range in pixels of both monitors: `start..end` on one, `linked_start..linked_end` on the other. A position on one is carried to the other in proportion. With pixels both ranges have the same length, so nothing changes there. `LinkedSeam` gets the optional `main_start` and `main_end`; an older Linked PC never sees a desk layout.

**No wall.** With a desk layout, a screen edge that has a seam anywhere lets the cursor through along its whole length: outside the seam it enters at the nearest end of the nearest seam. This holds in both directions. The corner dead zone then lies at the corners of the monitor, not at the ends of the seam. A part of the edge where another monitor of the same PC continues stays closed.

**Saved layouts.** The key of the arrangement includes the sizes. When a desk layout is in use and only a pixel entry fits the monitors, it is converted once: same side, and the middle of its longest seam stays the crossing point it was. If the result is not valid, it is snapped to the nearest valid place, else the preset for the saved side is used. The pixel entry stays, for the case that a size is missing later.

**Canvas.** Draws the layout in use. The label keeps the resolution and adds the diagonal in inches when the size is known. The heading "Screen Layout (To Scale)" stays and is then true. One line under it: "Place the screens as they stand on your desk." When a size is missing: "One screen does not report its size, so the layout uses pixels."

## 4. Where

| Part | Place |
|---|---|
| Reading and checking the size | `kvm/monitors.rs` |
| Desk layout | new `kvm/desk.rs`, and the same function in `topologyLayout.ts`; one shared fixture file holds both to the same results, as for the presets |
| Seams and crossing | `kvm/input_logic.rs`, `kvm/hooks.rs`, `kvm/commands.rs`, `kvm/protocol.rs`; also the drag strips in `kvm/dragdrop.rs` |
| Saved layouts | `kvm/layouts.rs`, `kvm/prefs.rs` |

Every place that does arithmetic with the origin or takes a monitor's pixels for its place is named in the plan and changed there: `detect_controller_edge_seams` (`along_px`, `relative_y`), `compute_linked_seams` (`main_offset`), `derive_remote_origin_from_link`, `resolve_remote_origin`, `handle_monitor_change_fallback`, `prepare`/`apply_controller_topology`, `link_engine`, the canvas.

## 5. Proof

- The numbers of §1: left at 216 mm, laptop top 102 mm below the monitor's top, comes in at 114 mm on the laptop, and back at 216 mm.
- There and back at every pixel of an edge drifts by at most one pixel of the coarser screen.
- All SPEC-24 tests pass unchanged without sizes.
- Old and new version linked with each other: pixels on both.
- A saved 1.4.0 layout for each of the four sides, converted.
- On two PCs (final test): a straight mouse movement across the gap; the portrait monitor; dragging a file across; a size that is wrong or missing.

## 6. Decisions

1. **No wall** (§3). Proposed: yes. The cost: an upper edge part that used to stop the pointer now lets it through; the corner dead zone still protects the corners.
2. **Presets** keep aligning the upper edges. Proposed: yes; the user drags once to match the desk.
3. **A size typed in by hand** for screens that report none, such as projectors. Proposed: not now; they work in pixels as before.
