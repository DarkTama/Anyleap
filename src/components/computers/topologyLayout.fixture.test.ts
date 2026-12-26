/** SPEC-38: Rust reads the same cases (`kvm/layouts.rs`), so both place the screens alike. */
import { describe, it, expect } from "vitest";
import {
  computePresetOrigin,
  computeSeams,
  normalizeMonitors,
  primarySeamSide,
} from "./topologyLayout";
import cases from "../../../src-tauri/tests/fixtures/kvm_layout_cases.json";
import type { EdgeSide } from "@/types/kvm";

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
