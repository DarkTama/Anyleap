/** The Devices page keeps a summary only; the settings controls live once in Settings. */
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const calls: Array<[string, Record<string, unknown> | undefined]> = [];
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
    calls.push([cmd, args]);
    return null;
  }),
}));
vi.mock("@tauri-apps/api/event", () => ({ emit: vi.fn(async () => {}) }));

import { ModeSettingsPanel } from "../ModeSettingsPanel";
import { defaultModeDefaults } from "@/lib/modeSettings";
import { useAppStore } from "@/store/useAppStore";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let el: HTMLDivElement;

const render = async (node: ReactNode) => {
  el = document.createElement("div");
  document.body.appendChild(el);
  root = createRoot(el);
  await act(async () => root.render(node));
};

describe("ModeSettingsPanel summary", () => {
  beforeEach(() => {
    calls.length = 0;
    useAppStore.setState({ modeDefaults: defaultModeDefaults(), currentMode: "mirror" });
  });
  afterEach(async () => {
    await act(async () => root.unmount());
    el.remove();
  });

  it("shows a read-only Mirror summary with no settings controls, and reads values live", async () => {
    useAppStore.setState({
      modeDefaults: {
        ...defaultModeDefaults(),
        mirror: {
          ...defaultModeDefaults().mirror,
          noAudio: true,
          showTouches: true,
          scroll: { ...defaultModeDefaults().mirror.scroll, style: "paged", speed: 2 },
        },
      },
    });
    await render(<ModeSettingsPanel mode="mirror" adbSerial={null} />);
    expect(el.textContent).toContain("Mirror settings");
    expect(el.textContent).toContain("Show touches");
    expect(el.textContent).toContain("Paged (short videos)");
    expect(el.textContent).toContain("Off");
    expect(el.querySelectorAll('[role="switch"], [role="radio"], input, select')).toHaveLength(0);
    expect(Array.from(el.querySelectorAll("button")).map((b) => b.textContent)).toEqual([
      "More settings",
    ]);

    await act(async () => {
      useAppStore.setState({
        modeDefaults: {
          ...useAppStore.getState().modeDefaults,
          mirror: { ...useAppStore.getState().modeDefaults.mirror, showTouches: false },
        },
      });
    });
    const showTouchesRow = Array.from(el.querySelectorAll("dt")).find(
      (dt) => dt.textContent === "Show touches",
    )!;
    expect(showTouchesRow.nextElementSibling?.textContent).toBe("Off");
  });

  it("opens Settings > Phone mirroring on Mirror's tab from More settings", async () => {
    await render(<ModeSettingsPanel mode="mirror" adbSerial={null} />);
    const heard: Array<{ section: string; mode: string }> = [];
    const listener = (e: Event) =>
      heard.push((e as CustomEvent<{ section: string; mode: string }>).detail);
    window.addEventListener("anyleap:open-settings", listener);
    try {
      const more = Array.from(el.querySelectorAll("button")).find(
        (b) => b.textContent === "More settings",
      )!;
      await act(async () => more.click());
      expect(heard).toEqual([{ section: "phone", mode: "mirror" }]);
    } finally {
      window.removeEventListener("anyleap:open-settings", listener);
    }
  });

  it("shows a read-only Flex summary, opens the Flex tab, and keeps Reset Density only with adb", async () => {
    useAppStore.setState({
      modeDefaults: {
        ...defaultModeDefaults(),
        flex: {
          ...defaultModeDefaults().flex,
          flexDisplaySize: "1920x1080/200",
          flexHome: "phone",
          hideVirtualTaskbar: true,
          keepFlexOn: true,
          showTaskbar: false,
        },
      },
    });
    await render(<ModeSettingsPanel mode="flex" adbSerial="USB1" />);
    expect(el.textContent).toContain("1920x1080/200");
    expect(el.textContent).toContain("Phone's own home");
    expect(el.textContent).toContain("Hide Android taskbar");
    expect(el.textContent).toContain("Keep Flex on when the phone is locked");
    expect(el.querySelectorAll('[role="switch"], [role="radio"], input, select')).toHaveLength(0);
    expect(Array.from(el.querySelectorAll("button")).map((b) => b.textContent)).toEqual([
      "Reset Density",
      "More settings",
    ]);

    const heard: Array<{ section: string; mode: string }> = [];
    const listener = (e: Event) =>
      heard.push((e as CustomEvent<{ section: string; mode: string }>).detail);
    window.addEventListener("anyleap:open-settings", listener);
    try {
      const more = Array.from(el.querySelectorAll("button")).find(
        (b) => b.textContent === "More settings",
      )!;
      await act(async () => more.click());
      expect(heard).toEqual([{ section: "phone", mode: "flex" }]);
    } finally {
      window.removeEventListener("anyleap:open-settings", listener);
    }

    const reset = Array.from(el.querySelectorAll("button")).find(
      (b) => b.textContent === "Reset Density",
    )!;
    await act(async () => reset.click());
    expect(calls).toContainEqual(["reset_device_display", { serial: "USB1" }]);

    await act(async () => root.unmount());
    el.remove();
    await render(<ModeSettingsPanel mode="flex" adbSerial={null} />);
    expect(Array.from(el.querySelectorAll("button")).map((b) => b.textContent)).toEqual([
      "More settings",
    ]);
  });
});
