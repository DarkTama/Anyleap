# ADR-0015: The Screen Layout of Two PCs Is in Millimetres

- **Status:** Accepted (2026-12-27)
- **Deciders:** AnyLeap maintainers
- **Related:** [SPEC-40](../specs/SPEC-40-real-size-layout.md), [SPEC-24](../specs/SPEC-24-per-monitor-layout.md)

## Decision

When every monitor of both PCs reports a plausible size, the two PCs are laid out in tenths of a millimetre. A seam keeps its range in pixels of both monitors, so the hooks, the receiver and the drag strips stay in pixels. A stored origin always says its unit.

## Why pixels were not enough

Pixels differ in size between screens. With a laptop screen beside a desktop monitor the cursor came out centimetres away from where it left, and moving the screens in the layout repaired this at one height only.

## Without sizes

If any monitor of either PC has no size (or an older version on the other PC sends none), both use pixels, as before. An origin of the other unit is converted, never used as it is.
