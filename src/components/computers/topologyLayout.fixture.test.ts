/** SPEC-38: Rust reads the same cases (`kvm/layouts.rs`), so both place the screens alike. */
import { describe, it, expect } from "vitest";
import {
  computePresetOrigin,
  computeSeams,
  deskLayout,
  normalizeMonitors,
  primarySeamSide,
  snapRemoteOrigin,
} from "./topologyLayout";
import cases from "../../../src-tauri/tests/fixtures/kvm_layout_cases.json";
import deskCases from "../../../src-tauri/tests/fixtures/kvm_desk_cases.json";
import type { EdgeSide, MonitorDisplay } from "@/types/kvm";

describe("layout cases shared with Rust", () => {
  it.each(cases)("$name", (c) => {
    const side = c.side as EdgeSide;
    const origin = computePresetOrigin(c.main, c.peer, side);
    expect(origin).toEqual(c.origin);
    const seams = computeSeams(
      normalizeMonitors(c.main, undefined, "local"),
      normalizeMonitors(c.peer, undefined, "peer"),
      origin
    );
    expect(primarySeamSide(seams, side)).toBe(c.primarySide);
  });
});

describe("desk cases shared with Rust", () => {
  const rects = (list: MonitorDisplay[]) => list.map((m) => [m.x, m.y, m.width, m.height]);

  it.each(deskCases)("$name", (c) => {
    // JSON types `mm` as number[].
    const got = deskLayout(c.main as MonitorDisplay[], c.linked as MonitorDisplay[]);
    expect(got.unit).toBe(c.unit);
    expect(rects(got.main)).toEqual(c.expected.main);
    expect(rects(got.linked)).toEqual(c.expected.linked);
    expect(got.main.map((m) => m.id)).toEqual(c.main.map((m) => m.id));
    // A drag of the window: Rust takes the same origin as it is (`desk.rs`).
    if (c.drag) {
      const snap = snapRemoteOrigin({
        mainMonitors: got.main,
        linkedMonitors: got.linked,
        candidateOrigin: { x: c.drag.candidate[0], y: c.drag.candidate[1] },
        scale: c.drag.scale,
      });
      expect(snap.valid).toBe(true);
      expect([snap.origin.x, snap.origin.y]).toEqual(c.drag.origin);
    }
  });
});
