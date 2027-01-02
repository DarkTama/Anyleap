/** The Companion card and the notices above the paths (SPEC-44; from the SPEC-35 card tests). */
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CompanionInfo } from "@/lib/types";

const unpair = vi.fn((..._args: unknown[]) => Promise.resolve());

vi.mock("@/lib/tauri", () => ({
  phoneLinkUnpair: (...args: unknown[]) => unpair(...args),
}));
vi.mock("@/lib/deviceSync", () => ({
  syncDevicesAndMigrate: vi.fn(() => Promise.resolve()),
}));

import { CompanionStateChip, latencyBand } from "../Chip";
import { CompanionCard } from "../PathCards";
import { applyLinkStatus } from "@/lib/companionLatency";

const info: CompanionInfo = {
  deviceId: "abc",
  name: "My phone",
  connected: true,
  rttMs: 12,
  debug: null,
  foreignAdb: false,
  linkQuestion: null,
};

describe("companion status", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    unpair.mockClear();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  const render = (node: React.ReactNode) => {
    act(() => root.render(node));
    return container.textContent ?? "";
  };
  const click = async (label: string) => {
    const button = [...container.querySelectorAll("button")].find((b) => b.textContent === label);
    expect(button, label).toBeTruthy();
    await act(async () => button!.click());
  };

  it("bands latency", () => {
    expect(latencyBand(49)).toBe("Good");
    expect(latencyBand(50)).toBe("Fair");
    expect(latencyBand(150)).toBe("Fair");
    expect(latencyBand(151)).toBe("Poor");
  });

  it("applies a latency sample without relisting, and shows none offline", () => {
    const relist = vi.fn();
    render(<CompanionStateChip companion={info} />);
    act(() => applyLinkStatus({ deviceId: "abc", connected: true, rttMs: 200 }, relist));
    expect(container.textContent).toBe("Connected · 200 ms · Poor");
    expect(relist).not.toHaveBeenCalled();
    act(() => applyLinkStatus({ deviceId: "abc", connected: false, rttMs: null }, relist));
    expect(relist).toHaveBeenCalledTimes(1);
    expect(container.textContent).toBe("Connected · 12 ms · Good");
    expect(render(<CompanionStateChip companion={{ ...info, connected: false }} />)).toBe(
      "Not connected",
    );
  });

  it("removes an offline pairing after a confirmation", async () => {
    expect(render(<CompanionCard companion={info} />)).not.toContain("Remove");
    render(<CompanionCard companion={{ ...info, connected: false }} />);
    await click("Remove");
    expect(unpair).not.toHaveBeenCalled();
    await click("Remove pairing");
    expect(unpair).toHaveBeenCalledWith("abc");
  });
});
