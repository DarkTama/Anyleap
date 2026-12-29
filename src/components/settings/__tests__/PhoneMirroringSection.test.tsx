import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/lib/persist", async (orig) => ({
  ...(await orig<typeof import("@/lib/persist")>()),
  saveModeDefaults: vi.fn(async () => {}),
  saveModeDefaultsNotice: vi.fn(async () => {}),
}));
vi.mock("@/lib/tauri", () => ({
  getSystemResolution: vi.fn(async () => [1920, 1080]),
  getScrollMultiplier: vi.fn(async () => null),
  setScrollFeel: vi.fn(async () => null),
  restartWithAudioBuffer: vi.fn(async () => null),
  getVcamStatus: vi.fn(async () => ({
    supported: true,
    registered: true,
    enumerable: true,
    active: false,
    inUse: false,
    paused: false,
    consumerCount: 0,
    state: "stopped",
    dllPath: null,
    lastError: null,
  })),
  registerVcam: vi.fn(async () => ({
    supported: true,
    registered: true,
    enumerable: true,
    active: false,
    inUse: false,
    paused: false,
    consumerCount: 0,
    state: "stopped",
    dllPath: null,
    lastError: null,
  })),
  unregisterVcam: vi.fn(async () => ({
    supported: true,
    registered: false,
    enumerable: false,
    active: false,
    inUse: false,
    paused: false,
    consumerCount: 0,
    state: "stopped",
    dllPath: null,
    lastError: null,
  })),
  startVcamTest: vi.fn(async () => {}),
  stopVcam: vi.fn(async () => {}),
  setVcamMirror: vi.fn(async () => {}),
}));

import { PhoneMirroringSection } from "../PhoneMirroringSection";
import { useAppStore } from "@/store/useAppStore";
import { defaultModeDefaults } from "@/lib/modeSettings";
import { saveModeDefaults } from "@/lib/persist";
import { getScrollMultiplier, restartWithAudioBuffer, setScrollFeel } from "@/lib/tauri";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let el: HTMLDivElement;

async function mount() {
  el = document.createElement("div");
  document.body.appendChild(el);
  root = createRoot(el);
  await act(async () => {
    root.render(<PhoneMirroringSection />);
  });
}
const tab = (name: string) =>
  Array.from(el.querySelectorAll<HTMLElement>('[role="tab"]')).find((t) => t.textContent === name)!;
const sw = (label: string) =>
  Array.from(el.querySelectorAll<HTMLElement>('[role="switch"]')).find(
    (b) => document.getElementById(b.getAttribute("aria-labelledby")!)?.textContent === label,
  )!;

describe("PhoneMirroringSection", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useAppStore.setState({
      modeDefaults: defaultModeDefaults(),
      modeDefaultsNotice: false,
      currentMode: "flex",
    });
  });
  afterEach(async () => {
    await act(async () => root.unmount());
    el.remove();
  });

  it("renders four mode tabs; selecting a tab writes no settings", async () => {
    await mount();
    const names = Array.from(el.querySelectorAll('[role="tab"]')).map((t) => t.textContent);
    expect(names).toEqual(["Mirror", "Flex", "Camera", "High fidelity"]);
    const before = structuredClone(useAppStore.getState().modeDefaults);
    for (const n of ["Flex", "Camera", "High fidelity", "Mirror"]) {
      await act(async () => tab(n).click());
    }
    expect(useAppStore.getState().modeDefaults).toEqual(before);
    expect(saveModeDefaults).not.toHaveBeenCalled();
    expect(useAppStore.getState().currentMode).toBe("flex");
  });

  it("opens the requested mode tab when targetMode updates", async () => {
    el = document.createElement("div");
    document.body.appendChild(el);
    root = createRoot(el);
    await act(async () => {
      root.render(<PhoneMirroringSection targetMode={{ mode: "flex", tick: 1 }} />);
    });
    expect(tab("Flex").getAttribute("aria-selected")).toBe("true");
  });

  it("Camera then Mirror leaves Mirror audio unchanged", async () => {
    await mount();
    await act(async () => tab("Camera").click());
    await act(async () => sw("Use the phone microphone on this PC").click());
    expect(useAppStore.getState().modeDefaults.camera.playAudio).toBe(false);
    await act(async () => tab("Mirror").click());
    expect(useAppStore.getState().modeDefaults.mirror.noAudio).toBe(false);
    expect(sw("Play phone audio on this PC").getAttribute("aria-checked")).toBe("true");
  });

  it("the audio switch writes the inverted flag to the selected mode only", async () => {
    await mount();
    await act(async () => tab("High fidelity").click());
    const before = structuredClone(useAppStore.getState().modeDefaults);
    await act(async () => sw("Play phone audio on this PC").click());
    const after = useAppStore.getState().modeDefaults;
    expect(after.hifi.noAudio).toBe(true);
    expect(after.mirror).toEqual(before.mirror);
    expect(after.flex).toEqual(before.flex);
    expect(after.camera).toEqual(before.camera);
    expect(saveModeDefaults).toHaveBeenCalledTimes(1);
  });

  it("Flex display controls exist on the Flex tab only; the taskbar switch shows with both Flex homes", async () => {
    await mount();
    expect(el.textContent).not.toContain("Virtual display size");
    expect(el.textContent).not.toContain("Show taskbar");
    expect(el.textContent).not.toContain("Quality preset");
    expect(el.textContent).not.toContain("Flex display (desktop mode)");
    await act(async () => tab("Flex").click());
    expect(el.textContent).toContain("Virtual display size");
    expect(el.textContent).toContain("Flex home");
    expect(el.textContent).toContain("AnyFlex");
    expect(el.textContent).toContain("Phone's own home");
    expect(el.textContent).toContain("Hide Android taskbar");
    expect(el.textContent).toContain("Used when Flex opens on the phone's own home.");
    expect(sw("Show taskbar").getAttribute("aria-checked")).toBe("true");
    await act(async () => sw("Show taskbar").click());
    expect(useAppStore.getState().modeDefaults.flex.showTaskbar).toBe(false);
    expect(useAppStore.getState().modeDefaults.mirror.showTaskbar).toBe(true);
    expect(el.textContent).toContain("Restore phone home screen after Flex");
    expect(sw("Restore phone home screen after Flex").getAttribute("aria-checked")).toBe("true");
    await act(async () => sw("Restore phone home screen after Flex").click());
    expect(useAppStore.getState().modeDefaults.flex.restoreLauncherAfterFlex).toBe(false);

    const radio = (name: string) =>
      Array.from(el.querySelectorAll<HTMLElement>('[role="radio"]')).find(
        (r) => r.textContent === name,
      )!;
    await act(async () => radio("Phone's own home").click());
    expect(useAppStore.getState().modeDefaults.flex.flexHome).toBe("phone");
    expect(useAppStore.getState().modeDefaults.mirror.flexHome).toBe("anyflex");
    expect(el.textContent).toContain("Hide Android taskbar");
    expect(el.textContent).toMatch(/for the phone's own home/i);
    expect(el.textContent).not.toContain("Used when Flex opens on the phone's own home.");
    await act(async () => sw("Hide Android taskbar").click());
    expect(useAppStore.getState().modeDefaults.flex.hideVirtualTaskbar).toBe(true);

    await act(async () => radio("AnyFlex").click());
    expect(el.textContent).toContain("Used when Flex opens on the phone's own home.");
    await act(async () => tab("High fidelity").click());
    expect(el.textContent).not.toContain("Virtual display size");
    expect(el.textContent).not.toContain("Show taskbar");
    expect(el.textContent).not.toContain("Flex home");
  });

  it("aspect-ratio switch is disabled with a reason while one-window mode is on", async () => {
    await mount();
    const row = sw("Keep phone aspect ratio");
    expect(row.hasAttribute("disabled")).toBe(true);
    expect(el.textContent).toContain("Not available while the phone is shown in one AnyLeap window.");
    await act(async () => sw("Show phone in one AnyLeap window").click());
    expect(sw("Keep phone aspect ratio").hasAttribute("disabled")).toBe(false);
  });

  it("on-screen keyboard switch is disabled with helper text on Flex, but toggles on Mirror and High fidelity", async () => {
    useAppStore.setState({
      modeDefaults: {
        ...defaultModeDefaults(),
        flex: { ...defaultModeDefaults().flex, noKeyboardIme: false },
      },
    });
    await mount();
    expect(sw("Use Android on-screen keyboard").hasAttribute("disabled")).toBe(false);
    await act(async () => sw("Use Android on-screen keyboard").click());
    expect(useAppStore.getState().modeDefaults.mirror.noKeyboardIme).toBe(true);

    await act(async () => tab("High fidelity").click());
    expect(sw("Use Android on-screen keyboard").hasAttribute("disabled")).toBe(false);
    await act(async () => sw("Use Android on-screen keyboard").click());
    expect(useAppStore.getState().modeDefaults.hifi.noKeyboardIme).toBe(true);

    const callsBeforeFlex = vi.mocked(saveModeDefaults).mock.calls.length;
    await act(async () => tab("Flex").click());
    const flexRow = sw("Use Android on-screen keyboard");
    expect(flexRow.hasAttribute("disabled")).toBe(true);
    expect(flexRow.getAttribute("aria-checked")).toBe("false");
    expect(el.textContent).toContain(
      "Not used in Flex. PC typing works, and the phone's keyboard may appear on the phone while you type in Flex.",
    );
    await act(async () => flexRow.click());
    expect(useAppStore.getState().modeDefaults.flex.noKeyboardIme).toBe(false);
    expect(vi.mocked(saveModeDefaults).mock.calls.length).toBe(callsBeforeFlex);
  });

  it("every switch has a visible label and the embedded helper names no product", async () => {
    await mount();
    for (const b of el.querySelectorAll<HTMLElement>('[role="switch"]')) {
      const label = document.getElementById(b.getAttribute("aria-labelledby")!);
      expect(label?.textContent?.length).toBeGreaterThan(0);
    }
    expect(el.textContent).toContain("Keeps the phone view and its toolbar together.");
  });

  it("shows the one-time audio notice and dismiss clears it", async () => {
    useAppStore.setState({ modeDefaultsNotice: true });
    await mount();
    expect(el.textContent).toContain(
      "Audio is now on in Mirror, Flex and High fidelity. Turn it off per mode here.",
    );
    const dismiss = Array.from(el.querySelectorAll("button")).find((b) => b.textContent === "Dismiss")!;
    await act(async () => dismiss.click());
    expect(useAppStore.getState().modeDefaultsNotice).toBe(false);
    expect(el.textContent).not.toContain("Audio is now on");
  });

  it("quality segments write only the selected mode and Custom shows for odd values", async () => {
    await mount();
    const sharp = Array.from(el.querySelectorAll<HTMLElement>('[role="radio"]')).find(
      (r) => r.textContent === "Sharp",
    )!;
    await act(async () => sharp.click());
    const d = useAppStore.getState().modeDefaults;
    expect(d.mirror.videoBitRate).toBe(16_000_000);
    expect(d.flex.videoBitRate).toBe(8_000_000);
    useAppStore.getState().updateMode("mirror", { maxFps: 45 });
    await act(async () => {});
    expect(el.textContent).toContain("Custom");
  });

  it("renders M-C1 and M-C2 on the Camera tab and persists virtualCameraEnabled and mirrorHorizontal", async () => {
    await mount();
    await act(async () => tab("Camera").click());
    expect(el.textContent).toContain("Use as a Windows virtual camera");
    expect(el.textContent).toContain("Mirror camera image horizontally");

    const vcamSwitch = sw("Use as a Windows virtual camera");
    const flipSwitch = sw("Mirror camera image horizontally");
    expect(vcamSwitch.getAttribute("aria-checked")).toBe("true");
    expect(flipSwitch.getAttribute("aria-checked")).toBe("false");

    await act(async () => flipSwitch.click());
    expect(useAppStore.getState().modeDefaults.camera.mirrorHorizontal).toBe(true);

    await act(async () => vcamSwitch.click());
    expect(useAppStore.getState().modeDefaults.camera.virtualCameraEnabled).toBe(false);
  });

  it("renders Scrolling group with style, speed, Touchpad speed, and Smooth scrolling switch, disables controls under Paged, and hides Phase 3", async () => {
    useAppStore.setState({ sessions: [], sessionModes: {} });
    await mount();
    expect(el.textContent).toContain("Scrolling");
    expect(el.textContent).toContain("Scroll style");
    expect(el.textContent).toContain("Smooth (reading)");
    expect(el.textContent).toContain("Paged (short videos)");
    expect(el.textContent).toContain("Scroll speed");
    expect(el.textContent).toContain("Matches the phone's normal feel.");
    expect(el.textContent).toContain("Touchpad speed");
    expect(el.textContent).toContain(
      "Touchpads already scroll precisely, so this has its own speed.",
    );
    expect(el.textContent).toContain("Smooth scrolling");
    expect(el.textContent).toContain(
      "Glides between wheel notches. Adds a little delay, so turn it off for games.",
    );
    expect(el.textContent).not.toContain("Touchpad momentum");

    const smoothSwitch = sw("Smooth scrolling");
    expect(smoothSwitch.getAttribute("aria-checked")).toBe("true");
    expect(smoothSwitch.hasAttribute("disabled")).toBe(false);

    // High fidelity defaults Smooth scrolling to off.
    await act(async () => tab("High fidelity").click());
    expect(sw("Smooth scrolling").getAttribute("aria-checked")).toBe("false");

    await act(async () => tab("Mirror").click());
    const speedSelect = Array.from(el.querySelectorAll<HTMLSelectElement>("select")).find((sel) =>
      Array.from(sel.options).some((o) => o.value === "auto"),
    )!;
    expect(speedSelect.value).toBe("auto");
    expect(speedSelect.disabled).toBe(false);

    const touchpadLabel = Array.from(el.querySelectorAll("label")).find(
      (l) => l.textContent === "Touchpad speed",
    )!;
    const touchpadSelect = el.querySelector<HTMLSelectElement>(`#${touchpadLabel.htmlFor}`)!;
    expect(touchpadSelect.value).toBe("1");
    expect(touchpadSelect.disabled).toBe(false);
    expect(Array.from(touchpadSelect.options).map((o) => o.value)).toEqual([
      "0.5",
      "0.75",
      "1",
      "1.25",
      "1.5",
      "1.75",
      "2",
      "2.25",
      "2.5",
      "2.75",
      "3",
    ]);

    const pagedBtn = Array.from(el.querySelectorAll<HTMLElement>('[role="radio"]')).find(
      (r) => r.textContent === "Paged (short videos)",
    )!;
    await act(async () => pagedBtn.click());
    expect(useAppStore.getState().modeDefaults.mirror.scroll.style).toBe("paged");
    expect(useAppStore.getState().modeDefaults.flex.scroll.style).toBe("smooth");
    expect(speedSelect.disabled).toBe(true);
    expect(touchpadSelect.disabled).toBe(true);
    expect(sw("Smooth scrolling").hasAttribute("disabled")).toBe(true);
    expect(el.textContent).toContain("Not used in Paged style.");
  });

  it("toggling Smooth scrolling and Touchpad speed writes only the selected mode and updates running sessions live", async () => {
    useAppStore.setState({
      sessions: [{ id: "s1", serial: "DEV1", pid: 1, started_at: 1, mode: "display" }],
      sessionModes: { s1: "mirror" },
      currentMode: "mirror",
    });
    await mount();
    await act(async () => sw("Smooth scrolling").click());
    expect(useAppStore.getState().modeDefaults.mirror.scroll.smooth).toBe(false);
    expect(useAppStore.getState().modeDefaults.flex.scroll.smooth).toBe(true);
    expect(setScrollFeel).toHaveBeenCalledWith("DEV1", {
      style: "smooth",
      speedMode: "auto",
      manual: 1,
      touchpadSpeed: 1,
      smooth: false,
      inertia: "off",
    });

    const touchpadLabel = Array.from(el.querySelectorAll("label")).find(
      (l) => l.textContent === "Touchpad speed",
    )!;
    const touchpadSelect = el.querySelector<HTMLSelectElement>(`#${touchpadLabel.htmlFor}`)!;
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")!.set!;
      setter.call(touchpadSelect, "1.75");
      touchpadSelect.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(useAppStore.getState().modeDefaults.mirror.scroll.touchpadSpeed).toBe(1.75);
    expect(useAppStore.getState().modeDefaults.flex.scroll.touchpadSpeed).toBe(1);
    expect(setScrollFeel).toHaveBeenLastCalledWith("DEV1", {
      style: "smooth",
      speedMode: "auto",
      manual: 1,
      touchpadSpeed: 1.75,
      smooth: false,
      inertia: "off",
    });
  });

  it("shows live Auto multiplier when a session of the active mode is running", async () => {
    vi.mocked(getScrollMultiplier).mockResolvedValueOnce(2.5);
    useAppStore.setState({
      sessions: [{ id: "s1", serial: "DEV1", pid: 1, started_at: 1, mode: "display" }],
      sessionModes: { s1: "flex" },
      currentMode: "flex",
    });
    await mount();
    await act(async () => tab("Flex").click());
    expect(el.textContent).toContain("Auto matches the phone's normal feel. Currently 2.5x on this screen.");
  });

  it("renders Audio buffer options, disables when audio is off, edits only the active mode, and restarts running sessions in place", async () => {
    useAppStore.setState({ sessions: [], sessionModes: {}, currentMode: "mirror" });
    await mount();
    const radio = (name: string) =>
      Array.from(el.querySelectorAll<HTMLButtonElement>('[role="radio"]')).find(
        (r) => r.textContent === name,
      )!;
    const bufferGroup = el.querySelector<HTMLElement>(
      '[role="radiogroup"][aria-labelledby]',
    );
    expect(bufferGroup).toBeTruthy();
    expect(el.textContent).toContain("Audio buffer");
    expect(el.textContent).toContain(
      "On weak Wi-Fi, a bigger buffer stops crackling at the cost of a little delay. USB is the most stable.",
    );
    expect(radio("Auto").getAttribute("aria-checked")).toBe("true");
    for (const label of ["Auto", "50 ms", "100 ms", "200 ms"]) {
      expect(radio(label)).toBeTruthy();
    }

    // Idle edit writes only the selected mode and does not restart.
    await act(async () => radio("200 ms").click());
    expect(useAppStore.getState().modeDefaults.mirror.audioBuffer).toBe(200);
    expect(useAppStore.getState().modeDefaults.flex.audioBuffer).toBe("auto");
    expect(useAppStore.getState().modeDefaults.hifi.audioBuffer).toBe("auto");
    expect(restartWithAudioBuffer).not.toHaveBeenCalled();

    // Turning audio off disables Audio buffer with guidance.
    await act(async () => sw("Play phone audio on this PC").click());
    expect(radio("100 ms").disabled).toBe(true);
    expect(el.textContent).toContain("Turn on Play phone audio on this PC to adjust the buffer.");
    await act(async () => radio("100 ms").click());
    expect(useAppStore.getState().modeDefaults.mirror.audioBuffer).toBe(200);

    // Running wireless session on Flex shows live Auto buffer and restarts in place on change.
    await act(async () => {
      useAppStore.setState({
        sessions: [
          { id: "s-wifi", serial: "192.168.1.24:36431", pid: 2, started_at: 1, mode: "display" },
        ],
        sessionModes: { "s-wifi": "flex" },
        currentMode: "flex",
      });
    });
    await act(async () => tab("Flex").click());
    expect(el.textContent).toContain("Currently 150 ms on Wi-Fi.");
    await act(async () => radio("100 ms").click());
    expect(useAppStore.getState().modeDefaults.flex.audioBuffer).toBe(100);
    expect(restartWithAudioBuffer).toHaveBeenCalledWith("192.168.1.24:36431", 100);

    // Mirror and an app's own window of one phone: each gets the new buffer, by name.
    vi.mocked(restartWithAudioBuffer).mockClear();
    const two = { serial: "S2", pid: 4, started_at: 1, mode: "display" as const };
    await act(async () => {
      useAppStore.setState({
        sessions: [
          { ...two, id: "mirrored", embedded: true },
          { ...two, id: "app", embedded: false, windowless: true },
        ],
        sessionModes: { mirrored: "flex", app: "flex" },
      });
    });
    await act(async () => radio("200 ms").click());
    expect(vi.mocked(restartWithAudioBuffer).mock.calls).toEqual([
      ["S2", 200, "mirrored"],
      ["S2", 200, "app"],
    ]);

    // Running USB session on High fidelity shows 50 ms on USB.
    await act(async () => {
      useAppStore.setState({
        sessions: [{ id: "s-usb", serial: "USB123", pid: 3, started_at: 1, mode: "display" }],
        sessionModes: { "s-usb": "hifi" },
        currentMode: "hifi",
      });
    });
    await act(async () => tab("High fidelity").click());
    expect(el.textContent).toContain("Currently 50 ms on USB.");
  });

  it("keeps the full per-mode settings once here, including the Flex DPI slider and size", async () => {
    useAppStore.setState({
      modeDefaults: {
        ...defaultModeDefaults(),
        flex: { ...defaultModeDefaults().flex, flexDisplaySize: "1920x1080/200" },
      },
    });
    await mount();
    // Mirror tab owns Show touches and Turn phone screen off.
    expect(el.querySelectorAll("input[type=range]")).toHaveLength(0);
    const mirrorLabels = Array.from(el.querySelectorAll('[role="switch"]')).map(
      (b) => document.getElementById(b.getAttribute("aria-labelledby")!)?.textContent,
    );
    expect(mirrorLabels.filter((l) => l === "Show touches on the phone")).toHaveLength(1);
    expect(mirrorLabels.filter((l) => l === "Turn phone screen off")).toHaveLength(1);

    await act(async () => tab("Flex").click());
    expect(el.textContent).toContain("Virtual display size");
    expect(el.textContent).toContain("Use this PC's resolution");
    expect(el.querySelectorAll("input[type=range]")).toHaveLength(1);
    const flexLabels = Array.from(el.querySelectorAll('[role="switch"]')).map(
      (b) => document.getElementById(b.getAttribute("aria-labelledby")!)?.textContent,
    );
    for (const label of [
      "Hide Android taskbar",
      "Keep Flex on when the phone is locked",
      "Show taskbar",
      "Restore phone home screen after Flex",
      "Turn phone screen off",
      "Show touches on the phone",
    ]) {
      expect(flexLabels.filter((l) => l === label), label).toHaveLength(1);
    }

    const size = el.querySelector<HTMLInputElement>('input[type="text"]')!;
    expect(size.value).toBe("1920x1080/200");
    const slider = el.querySelector<HTMLInputElement>('input[type="range"]')!;
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
      setter.call(slider, "320");
      slider.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(useAppStore.getState().modeDefaults.flex.flexDisplaySize).toBe("1920x1080/320");
    expect(useAppStore.getState().modeDefaults.mirror.flexDisplaySize).toBe("");
  });

  it("renders 'Keep mirror on when the phone's power button is pressed' on Mirror tab (default ON) and persists changes", async () => {
    await mount();
    const toggle = sw("Keep mirror on when the phone's power button is pressed");
    expect(toggle).toBeTruthy();
    expect(toggle.getAttribute("aria-checked")).toBe("true");
    expect(useAppStore.getState().modeDefaults.mirror.keepMirrorOnPowerPress).toBe(true);

    await act(async () => toggle.click());
    expect(toggle.getAttribute("aria-checked")).toBe("false");
    expect(useAppStore.getState().modeDefaults.mirror.keepMirrorOnPowerPress).toBe(false);
    expect(saveModeDefaults).toHaveBeenCalledTimes(1);
    expect(vi.mocked(saveModeDefaults).mock.calls[0][0].mirror.keepMirrorOnPowerPress).toBe(false);

    await act(async () => tab("Flex").click());
    expect(sw("Keep mirror on when the phone's power button is pressed")).toBeUndefined();
    await act(async () => tab("High fidelity").click());
    expect(sw("Keep mirror on when the phone's power button is pressed")).toBeUndefined();
  });
});
