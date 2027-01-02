/** SPEC-44: the page by what works now. Commands go to a fake `invoke`. */
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const calls: Array<[string, Record<string, unknown> | undefined]> = [];
const answers: Record<string, unknown> = {};

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
    calls.push([cmd, args]);
    if (cmd in answers) return answers[cmd];
    throw new Error(`no answer for ${cmd}`);
  }),
  convertFileSrc: (p: string) => p,
}));
vi.mock("@tauri-apps/api/event", () => ({
  emit: vi.fn(async () => {}),
  listen: vi.fn(async () => () => {}),
}));

import { StudioDeck } from "@/components/deck/StudioDeck";
import { launchSelected } from "@/components/deck/launch";
import { useAppStore } from "@/store/useAppStore";
import { usePhoneHubStore } from "@/stores/phoneHubStore";
import { useActivityStore } from "@/stores/activityStore";
import { defaultModeDefaults } from "@/lib/modeSettings";
import type { CompanionInfo, DeviceInfo, SavedDevice } from "@/lib/types";

const companion: CompanionInfo = {
  deviceId: "abc",
  name: "Test Phone",
  connected: true,
  rttMs: 5,
  debug: null,
  foreignAdb: false,
  linkQuestion: null,
  camera: true,
  screen: true,
  pcSound: true,
};
const USB: DeviceInfo = {
  serial: "USB1",
  hw_serial: "HW1",
  state: "device",
  model: "Model A",
  product: null,
  transports: { usb: "USB1", wifi: null },
};
const overLink = (patch: Partial<CompanionInfo> = {}, over: Partial<DeviceInfo> = {}): DeviceInfo => ({
  serial: "companion-abc",
  hw_serial: "HW1",
  state: "companion",
  model: "Model A",
  product: null,
  transports: { usb: null, wifi: null },
  companion: { ...companion, ...patch },
  ...over,
});
const savedPhone: SavedDevice = {
  id: "HW1",
  hw_serial: "HW1",
  label: "Saved Phone",
  host: "192.0.2.10",
  port: 5555,
  lastSerial: "192.0.2.10:5555",
};

let container: HTMLDivElement;
let root: Root;
const onOpenPair = vi.fn();
const onOpenPhone = vi.fn();

beforeEach(() => {
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  calls.length = 0;
  for (const key of Object.keys(answers)) delete answers[key];
  onOpenPair.mockClear();
  onOpenPhone.mockClear();
  useActivityStore.setState({ activities: [], loaded: true });
  usePhoneHubStore.getState().reset();
  useAppStore.setState({
    devices: [],
    savedDevices: [],
    sessions: [],
    helperWindows: { mirror: [], flex: [] },
    sessionModes: {},
    nicknames: {},
    selectedSerial: null,
    currentMode: "flex",
    openPanel: null,
    modeDefaults: defaultModeDefaults(),
    repairNeeded: {},
    reconnecting: {},
    error: null,
    timelineOpen: false,
  });
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

const page = async (state: Partial<ReturnType<typeof useAppStore.getState>> = {}) => {
  useAppStore.setState(state);
  await act(async () =>
    root.render(<StudioDeck onOpenPair={onOpenPair} onViewPhoneDetails={onOpenPhone} />),
  );
};
/** The main pane; the list on the left is asked on its own. */
const main = () => container.querySelector("main")!;
const list = () => container.querySelector("aside")!;
const region = (name: string) => main().querySelector<HTMLElement>(`[aria-label="${name}"]`);
const buttons = (scope: Element = main()) =>
  Array.from(scope.querySelectorAll("button")).map((b) => b.getAttribute("aria-label") ?? b.textContent);
const press = async (name: string, scope: Element = main()) => {
  const button = Array.from(scope.querySelectorAll("button")).find(
    (b) => (b.getAttribute("aria-label") ?? b.textContent) === name,
  );
  expect(button, `${name} in ${buttons(scope).join(" | ")}`).toBeTruthy();
  await act(async () => button!.click());
};
const cards = () =>
  Array.from(region("Ready to use")?.querySelectorAll("article") ?? []).map((a) =>
    a.getAttribute("aria-label"),
  );

describe("the four states", () => {
  it("both paths", async () => {
    await page({ devices: [{ ...USB, companion }] });
    expect(cards()).toEqual([
      "Mirror",
      "Flex",
      "Camera",
      "Audio only",
      "PC sound on this phone",
    ]);
    expect(region("Companion")!.textContent).toContain("Connected");
    expect(region("Companion")!.textContent).toContain("5 ms · Good");
    expect(region("Debugging")!.textContent).toContain("USB");
    expect(main().textContent).not.toMatch(/Needs debugging|Needs the Companion|Try now/);
    await press("Open Phone");
    expect(onOpenPhone).toHaveBeenCalledWith("USB1");
  });

  it("debugging only", async () => {
    answers.phone_link_install_state = { state: "missing", installed: null, bundled: "1.0" };
    await page({ devices: [USB] });
    expect(cards()).toEqual(["Mirror", "Flex", "Camera", "Audio only"]);
    expect(main().textContent).toContain("Needs the Companion");
    expect(main().textContent).toContain("Messages, notifications, Money, gallery");
    expect(buttons()).toContain("Install Companion");
  });

  it("debugging only with the Companion installed", async () => {
    answers.phone_link_install_state = { state: "current", installed: "1.0", bundled: "1.0" };
    await page({ devices: [USB] });
    expect(main().textContent).toContain("Open the Companion on the phone");
    expect(buttons()).not.toContain("Install Companion");
  });

  it("Companion only", async () => {
    answers.pc_sound_state = {
      deviceId: "abc",
      state: "idle",
      alsoPlayOnPc: false,
      pcSpeakers: "unmuted",
      why: null,
    };
    answers.pc_sound_start = null;
    await page({ devices: [overLink()] });
    expect(cards()).toEqual(["Show screen", "Camera", "PC sound on this phone"]);
    expect(main().textContent).toContain("Needs debugging");
    expect(main().textContent).toContain("Mirror with control, Flex, Audio only");
    expect(main().textContent).not.toContain("companion-abc");
    await press("Show screen");
    expect(calls).toContainEqual(["screen_open", { deviceId: "abc", sound: true }]);
    await press("Start PC sound on this phone");
    expect(calls).toContainEqual([
      "pc_sound_start",
      { deviceId: "abc", alsoPlayOnPc: false, mode: "all_pc" },
    ]);
    await act(async () => {
      main().querySelector<HTMLInputElement>('input[type="checkbox"]')!.click();
    });
    await press("Start PC sound on this phone");
    expect(calls).toContainEqual([
      "pc_sound_start",
      { deviceId: "abc", alsoPlayOnPc: true, mode: "all_pc" },
    ]);
    await press("Show how");
    expect(main().textContent).toContain("Developer options");
    expect(onOpenPair).not.toHaveBeenCalled();
    await press("Open Phone");
    expect(onOpenPhone).toHaveBeenCalledWith("companion-abc");
  });

  it("mirror through the phone helper is not named as missing", async () => {
    await page({ devices: [overLink({ control: { allowed: true, helper: true } })] });
    expect(main().textContent).toContain("Needs debugging");
    expect(main().textContent).toContain("Flex, Audio only");
    expect(main().textContent).not.toContain("Mirror with control, Flex");
  });

  it("Flex through the phone helper starts from the card and from the list", async () => {
    answers.flex_link_open = null;
    await page({ devices: [overLink({ control: { allowed: true, helper: true, flex: true } })] });
    expect(cards()).toEqual(["Mirror", "Flex", "Camera", "PC sound on this phone"]);
    expect(region("Needs debugging")!.textContent).toContain("Audio only");
    expect(region("Needs debugging")!.textContent).not.toContain("Mirror with control");
    expect(region("Needs debugging")!.textContent).not.toContain("Flex");
    await press("Start Flex");
    await press("Start Flex", list());
    expect(calls.filter(([c]) => c === "flex_link_open")).toEqual([
      ["flex_link_open", { deviceId: "abc" }],
      ["flex_link_open", { deviceId: "abc" }],
    ]);
    // Its settings, without what this way cannot do.
    await press("Flex settings");
    expect(main().textContent).toContain("Keep Flex on when the phone is locked");
    expect(main().textContent).not.toContain("Turn phone screen off");
    expect(buttons()).not.toContain("Reset Density");
  });

  it("hides Needs debugging when the helper already offers Mirror, Flex and Audio only", async () => {
    answers.pc_sound_state = {
      deviceId: "abc",
      state: "idle",
      alsoPlayOnPc: false,
      pcSpeakers: "unmuted",
      why: null,
    };
    await page({
      devices: [
        overLink({ control: { allowed: true, helper: true, flex: true, sound: true } }),
      ],
    });
    expect(cards()).toEqual([
      "Mirror",
      "Flex",
      "Camera",
      "Audio only",
      "PC sound on this phone",
    ]);
    expect(region("Needs debugging")).toBeNull();
  });

  it("a Flex card says what the phone lacks, and Needs debugging names Flex", async () => {
    await page({ devices: [overLink({ control: { allowed: false, helper: true, flex: true } })] });
    expect(cards()).toEqual(["Show screen", "Camera", "PC sound on this phone", "Flex"]);
    const flex = region("Flex")!;
    expect(flex.textContent).toContain("turn on May control this phone");
    expect(flex.querySelectorAll("button")).toHaveLength(0);
    expect(main().textContent).toContain("Mirror with control, Flex, Audio only");
    expect(buttons(list())).not.toContain("Start Flex");
  });

  it("a dead adb entry does not hide the Companion, whichever address is selected", async () => {
    const address = "192.0.2.10:5555";
    const dead: DeviceInfo = {
      serial: address,
      hw_serial: null,
      state: "offline",
      model: null,
      product: null,
      transports: { usb: null, wifi: address },
    };
    for (const selectedSerial of [address, "companion-abc", "HW1"]) {
      await page({ devices: [dead, overLink()], savedDevices: [savedPhone], selectedSerial });
      expect(cards(), selectedSerial).toEqual([
        "Show screen",
        "Camera",
        "PC sound on this phone",
        "Mirror",
        "Flex",
      ]);
      expect(region("Companion")!.textContent).toContain("Connected");
    }
  });

  it("never paired for debugging: Show how opens the pairing dialog", async () => {
    await page({ devices: [overLink({}, { hw_serial: null })] });
    await press("Show how");
    expect(onOpenPair).toHaveBeenCalled();
  });

  it("no path", async () => {
    answers.reconnect_wireless = { status: "unreachable" };
    await page({ savedDevices: [savedPhone] });
    expect(cards()).toEqual(["Mirror", "Flex"]);
    expect(main().textContent).toContain("Not connected");
    expect(main().querySelector("h2")!.textContent).toBe("Saved Phone");
    expect(buttons()).not.toContain("Open Phone");
    expect(buttons(list())).toEqual(["Saved Phone", "Rename Saved Phone", "Start Flex", "Add a phone"]);
    await press("Try now");
    expect(calls.map(([c]) => c)).toContain("reconnect_wireless");
  });

  it("a refusal over USB is answered on the phone, one over Wi-Fi by pairing again", async () => {
    await page({ devices: [{ ...USB, state: "unauthorized" }] });
    expect(main().textContent).toContain("The phone waits for your answer");
    expect(main().textContent).not.toContain("out of reach");
    const address = "192.0.2.10:5555";
    const refused = { ...USB, serial: address, state: "unauthorized" as const, transports: { usb: null, wifi: address } };
    await page({ devices: [refused], selectedSerial: address });
    expect(main().textContent).not.toContain("Allow USB debugging");
    expect(buttons()).toContain("Pair wireless debugging");
  });

  it("the list names the mode its button starts", async () => {
    await page({ devices: [USB], currentMode: "mirror" });
    expect(buttons(list())).toContain("Start Mirror");
  });

  it("says when the phone was last heard from", async () => {
    usePhoneHubStore.setState({
      overviewsBySerial: { "companion-abc": { updatedAtMs: Date.now(), androidVersion: "16" } as never },
    });
    await page({ devices: [overLink({ connected: false })] });
    expect(main().textContent).toMatch(/Android 16.*Last seen \d/);
  });
});

describe("questions and warnings", () => {
  it("asks whether it is the same phone, above the paths, with no view-only card", async () => {
    answers.phone_link_answer = null;
    await page({ devices: [overLink({ linkQuestion: { hwSerial: "HW2", model: "Model B" } })] });
    expect(main().textContent).toContain("Is Test Phone the same phone as Model B?");
    expect(cards()).toEqual(["Camera", "PC sound on this phone"]);
    expect(main().textContent).not.toContain("Needs debugging");
    await press("Same phone");
    expect(calls).toContainEqual([
      "phone_link_answer",
      { deviceId: "abc", hwSerial: "HW2", same: true },
    ]);
  });

  it("warns about an unknown debugger, on the page and in the list", async () => {
    await page({ devices: [overLink({ foreignAdb: true })] });
    expect(main().querySelector('[role="alert"]')!.textContent).toContain(
      "Another device is connected to this phone over debugging",
    );
    expect(list().textContent).toContain("Unknown debugger");
  });

  it("asks to pair again", async () => {
    await page({ savedDevices: [savedPhone], repairNeeded: { HW1: "Wireless debugging needs to be paired again" } });
    expect(list().textContent).toContain("Pair again");
    await press("Pair wireless debugging");
    expect(onOpenPair).toHaveBeenCalled();
  });

  it("asks for a newer Companion instead of starting screen, camera, and PC sound", async () => {
    await page({ devices: [overLink({ camera: false, screen: false, pcSound: false })] });
    expect(cards()).toEqual(["Show screen", "Camera", "PC sound on this phone"]);
    expect(region("Ready to use")!.querySelectorAll("button")).toHaveLength(0);
    expect(region("Ready to use")!.textContent).toContain("Update the Companion on the phone");
  });
});

describe("starting and stopping", () => {
  it("starting a card makes it the chosen mode and leaves every mode's settings", async () => {
    answers.start_mirror = { id: "s1", serial: "USB1", mode: "display" };
    await page({ devices: [USB] });
    const before = useAppStore.getState().modeDefaults;
    await press("Start Mirror");
    expect(useAppStore.getState().currentMode).toBe("mirror");
    expect(calls.map(([c]) => c)).toContain("start_mirror");
    await press("Camera settings and preview");
    await press("Flex settings");
    expect(useAppStore.getState().currentMode).toBe("flex");
    expect(useAppStore.getState().modeDefaults).toBe(before);
  });

  it("opens read-only summaries of Mirror and Flex in place with a link to Settings", async () => {
    await page({ devices: [USB] });
    expect(main().textContent).not.toContain("Show touches");
    await press("Mirror settings");
    expect(main().textContent).toContain("Show touches");
    expect(main().querySelectorAll('[role="switch"], [role="radio"], input, select')).toHaveLength(0);
    await press("Flex settings");
    expect(main().textContent).toContain("Flex home");
    expect(main().textContent).toContain("AnyFlex");
    expect(main().textContent).toContain("Hide Android taskbar");
    expect(main().querySelectorAll('[role="switch"], [role="radio"], input, select')).toHaveLength(0);
    expect(buttons()).not.toContain("Match PC Resolution");
    expect(buttons()).toContain("Reset Density");
    expect(buttons()).toContain("More settings");
    await act(async () => {
      useAppStore.setState({
        modeDefaults: {
          ...useAppStore.getState().modeDefaults,
          flex: { ...useAppStore.getState().modeDefaults.flex, flexHome: "phone" },
        },
      });
    });
    expect(useAppStore.getState().modeDefaults.mirror.flexHome).toBe("anyflex");
    expect(main().textContent).toContain("Phone's own home");
    const heard: Array<{ section: string; mode: string }> = [];
    const listener = (e: Event) =>
      heard.push((e as CustomEvent<{ section: string; mode: string }>).detail);
    window.addEventListener("anyleap:open-settings", listener);
    try {
      await press("More settings");
      expect(heard).toEqual([{ section: "phone", mode: "flex" }]);
    } finally {
      window.removeEventListener("anyleap:open-settings", listener);
    }
    await press("Flex settings");
    expect(main().textContent).not.toContain("Hide Android taskbar");
  });

  it("brings each panel a card opens into view", async () => {
    const scrolled = vi.fn();
    Element.prototype.scrollIntoView = scrolled;
    await page({ devices: [USB] });
    await press("Mirror settings");
    await press("Flex settings");
    expect(scrolled).toHaveBeenCalledTimes(2);
    delete (Element.prototype as Partial<Element>).scrollIntoView;
  });

  it("stops a camera session from the list and forgets it", async () => {
    answers.stop_mirror = null;
    await page({
      devices: [USB],
      sessions: [{ id: "c1", serial: "USB1", mode: "camera", pid: 1, started_at: 0 }],
    });
    await press("Stop", list());
    expect(calls).toContainEqual(["stop_mirror", { sessionId: "c1" }]);
    expect(useAppStore.getState().sessions).toEqual([]);
    expect(buttons(list())).not.toContain("Stop");
  });

  it("shows a running session in the header and on its card, with Stop", async () => {
    answers.stop_mirror = null;
    await page({
      devices: [USB],
      sessions: [{ id: "s1", serial: "USB1", mode: "display", pid: 1, started_at: 0 }],
      sessionModes: { s1: "flex" },
    });
    expect(main().querySelector("header")!.textContent).toContain("Flex running");
    expect(buttons(region("Ready to use")!)).toContain("Stop Flex");
    expect(buttons(list())).toContain("Stop");
    await press("Stop Flex", main().querySelector("header")!);
    expect(calls).toContainEqual(["stop_mirror", { sessionId: "s1" }]);
  });

  it("shows an open helper Mirror window as running and closes it from Stop", async () => {
    answers.screen_close_window = null;
    await page({
      devices: [overLink({ control: { allowed: true, helper: true } })],
      helperWindows: { mirror: ["abc"], flex: [] },
    });
    expect(main().querySelector("header")!.textContent).toContain("Mirror running");
    expect(cards()).toEqual(["Mirror", "Camera", "PC sound on this phone"]);
    expect(buttons(region("Ready to use")!)).toContain("Stop Mirror");
    expect(buttons(list())).toContain("Stop");
    await press("Stop Mirror", region("Ready to use")!);
    expect(calls).toContainEqual([
      "screen_close_window",
      { deviceId: "abc", flex: false },
    ]);
  });

  it("shows an open helper Flex window as running in the card and list, and stops it", async () => {
    answers.screen_close_window = null;
    await page({
      devices: [overLink({ control: { allowed: true, helper: true, flex: true } })],
      helperWindows: { mirror: [], flex: ["abc"] },
    });
    expect(main().querySelector("header")!.textContent).toContain("Flex running");
    expect(cards()).toEqual([
      "Mirror",
      "Flex",
      "Camera",
      "PC sound on this phone",
    ]);
    expect(buttons(region("Ready to use")!)).toContain("Stop Flex");
    expect(buttons(list())).toContain("Stop");
    await press("Stop", list());
    expect(calls).toContainEqual([
      "screen_close_window",
      { deviceId: "abc", flex: true },
    ]);
  });

  it("keeps the card and its Stop when the path drops", async () => {
    await page({
      savedDevices: [savedPhone],
      sessions: [{ id: "s1", serial: "192.0.2.10:5555", mode: "display", pid: 1, started_at: 0 }],
    });
    expect(cards()).toEqual(["Mirror", "Flex"]);
    expect(buttons(region("Ready to use")!)).toContain("Stop Mirror");
  });

  it("starts and stops Audio only", async () => {
    answers.phone_audio_start = null;
    answers.phone_audio_stop = null;
    await page({ devices: [USB] });
    await press("Start Audio");
    expect(calls).toContainEqual(["phone_audio_start", { serial: "USB1" }]);
    await press("Stop Audio only", region("Ready to use")!);
    expect(calls).toContainEqual(["phone_audio_stop", { serial: "USB1" }]);
  });
});

describe("camera start from the list", () => {
  it("asks once, and not again for the next phone selected", async () => {
    const other: DeviceInfo = { ...USB, serial: "USB2", hw_serial: "HW2", model: "Model B",
      transports: { usb: "USB2", wifi: null } };
    answers.list_device_cameras = [];
    answers.start_camera_mirror = { id: "c1", serial: "USB1", mode: "camera" };
    const starts = () => calls.filter(([c]) => c === "start_camera_mirror").length;
    await page({ devices: [USB, other], currentMode: "camera", selectedSerial: "USB1" });
    await press("Start camera", list());
    expect(starts()).toBe(1);
    await press("Model B", list());
    expect(starts()).toBe(1);
  });
  it("does not ask again by itself when the phone goes and comes back", async () => {
    answers.list_device_cameras = [];
    // Over at once: nothing keeps running, as after Stop on the phone.
    answers.start_camera_mirror = { id: "c1", serial: "USB1", mode: "camera" };
    const starts = () => calls.filter(([c]) => c === "start_camera_mirror").length;
    await page({ devices: [USB], currentMode: "camera", selectedSerial: "USB1" });
    await press("Start camera", list());
    expect(starts()).toBe(1);
    await act(async () => useAppStore.setState({ devices: [], sessions: [] }));
    await act(async () => useAppStore.setState({ devices: [USB] }));
    expect(starts()).toBe(1);
    // A click still starts.
    await press("Start camera", list());
    expect(starts()).toBe(2);
  });
});

describe("Debugging > More", () => {
  const wireless: DeviceInfo = {
    ...USB,
    serial: "192.0.2.10:5555",
    transports: { usb: null, wifi: "192.0.2.10:5555" },
  };

  it("holds the address and every debugging action", async () => {
    await page({ devices: [wireless], savedDevices: [savedPhone] });
    expect(main().textContent).not.toContain("192.0.2.10");
    expect(list().textContent).not.toContain("192.0.2.10");
    await press("More");
    expect(region("Debugging")!.textContent).toContain("192.0.2.10:5555");
    for (const name of [
      "Reconnect",
      "Disconnect",
      "Open link",
      "Call",
      "Troubleshoot",
      "Rescan devices",
      "Forget",
    ]) {
      expect(buttons(region("Debugging")!)).toContain(name);
    }
    await press("Troubleshoot");
    expect(useAppStore.getState().doctorOpen).toBe(true);
  });
});

describe("recent activity", () => {
  it("shows the last three entries of this phone and marks failures", async () => {
    const at = (n: number, title: string, deviceId: string) => ({
      id: String(n),
      kind: "mirror" as const,
      title,
      deviceId,
      at: 1_000 - n,
    });
    useActivityStore.setState({
      activities: [
        at(1, "Failed on the other phone", "HW9"),
        at(2, "Failed to start mirror", "HW1"),
        at(3, "Mirrored", "companion-abc"),
        at(4, "Sent a file", "abc"),
        at(5, "Too old", "HW1"),
        at(6, "Failed to start an older one", "HW1"),
      ],
    });
    await page({ devices: [overLink()] });
    const recent = region("Recent activity")!;
    expect(Array.from(recent.querySelectorAll("li")).map((li) => li.textContent)).toHaveLength(3);
    expect(recent.textContent).toContain("Sent a file");
    expect(recent.textContent).not.toMatch(/other phone|Too old/);
    expect(recent.querySelector('[aria-label="Failed"]')).not.toBeNull();
    // Every failure of this phone, also one that is no longer among the three.
    expect(recent.textContent).toContain("2 failed");
    await press("See all");
    expect(useAppStore.getState().timelineOpen).toBe(true);
  });
});

describe("start of a saved phone that is offline", () => {
  const connected = {
    status: "reconnected",
    serial: "192.0.2.10:5555",
    host: "192.0.2.10",
    port: 5555,
    hwSerial: "HW1",
  };

  it("connects once, then starts the chosen mode", async () => {
    answers.reconnect_wireless = connected;
    answers.start_mirror = { id: "s1", serial: "192.0.2.10:5555", mode: "display" };
    await page({ savedDevices: [savedPhone] });
    expect(cards()).toEqual(["Mirror", "Flex"]);
    expect(region("Ready to use")!.textContent).toContain("connect to the phone first");
    expect(buttons()).toContain("Try now");
    await press("Start Mirror");
    const names = calls.map(([c]) => c);
    expect(names.filter((c) => c === "reconnect_wireless")).toHaveLength(1);
    expect(names.indexOf("reconnect_wireless")).toBeLessThan(names.indexOf("start_mirror"));
    expect(useAppStore.getState().currentMode).toBe("mirror");
  });

  it("shows why it could not connect and starts nothing", async () => {
    answers.reconnect_wireless = { status: "unreachable" };
    await page({ savedDevices: [savedPhone] });
    await press("Start Flex");
    expect(calls.map(([c]) => c)).not.toContain("start_mirror");
    expect(useAppStore.getState().error).toBeTruthy();
  });

  it("is on the button in the list too", async () => {
    answers.reconnect_wireless = connected;
    answers.start_mirror = { id: "s1", serial: "192.0.2.10:5555", mode: "display" };
    await page({ savedDevices: [savedPhone] });
    await press("Start Flex", list());
    const names = calls.map(([c]) => c);
    expect(names.indexOf("reconnect_wireless")).toBeGreaterThanOrEqual(0);
    expect(names.indexOf("reconnect_wireless")).toBeLessThan(names.indexOf("start_mirror"));
  });
});

describe("an offline saved phone with nothing to start from the list", () => {
  it("has Connect there, which only connects", async () => {
    answers.reconnect_wireless = {
      status: "reconnected",
      serial: "192.0.2.10:5555",
      hwSerial: "HW1",
    };
    await page({ savedDevices: [savedPhone], currentMode: "camera" });
    await press("Connect", list());
    const names = calls.map(([c]) => c);
    expect(names).toContain("reconnect_wireless");
    expect(names.filter((c) => c.startsWith("start_"))).toEqual([]);
  });

  it("selects the phone as it is pressed, and shows the reconnect icon", async () => {
    // Still trying: nothing has come back yet.
    answers.reconnect_wireless = new Promise(() => {});
    const other = { ...savedPhone, id: "HW9", hw_serial: "HW9", label: "Other Phone" };
    await page({ devices: [USB], savedDevices: [other], currentMode: "camera", selectedSerial: "USB1" });
    const connect = Array.from(list().querySelectorAll("button")).find(
      (b) => b.textContent === "Connect",
    )!;
    expect(connect.querySelector(".lucide-refresh-cw")).not.toBeNull();
    await press("Connect", list());
    expect(useAppStore.getState().selectedSerial).toBe("192.0.2.10:5555");
  });
});

describe("a mode started from the command palette", () => {
  const names = () => calls.map(([c]) => c);

  it("connects a saved offline phone first", async () => {
    answers.reconnect_wireless = {
      status: "reconnected",
      serial: "192.0.2.10:5555",
      host: "192.0.2.10",
      port: 5555,
      hwSerial: "HW1",
    };
    answers.start_mirror = { id: "s1", serial: "192.0.2.10:5555", mode: "display" };
    useAppStore.setState({ savedDevices: [savedPhone], selectedSerial: savedPhone.lastSerial });
    await launchSelected("mirror");
    expect(names().indexOf("reconnect_wireless")).toBeGreaterThanOrEqual(0);
    expect(names().indexOf("reconnect_wireless")).toBeLessThan(names().indexOf("start_mirror"));
  });

  it("starts a phone that adb reaches at once", async () => {
    answers.start_mirror = { id: "s1", serial: "USB1", mode: "display" };
    useAppStore.setState({ devices: [USB], selectedSerial: "USB1" });
    await launchSelected("flex");
    expect(names()).toContain("start_mirror");
    expect(names()).not.toContain("reconnect_wireless");
  });
});

describe("Companion connected while USB says unauthorized", () => {
  const waiting = overLink({}, {
    serial: "USB1",
    state: "unauthorized",
    transports: { usb: "USB1", wifi: null },
  });

  it("opens the Phone tab, keeps the hint, and offers a camera without microphone", async () => {
    answers.list_device_cameras = [];
    await page({ devices: [waiting] });
    expect(region("Debugging")!.textContent).toContain("Allow USB debugging");
    await press("Open Phone");
    expect(onOpenPhone).toHaveBeenCalledWith("USB1");
    await press("Camera settings and preview");
    expect(buttons()).toContain("Torch");
    expect(buttons()).not.toContain("Mic");
  });
});

it("counts only the failures the list shows", async () => {
  useActivityStore.setState({
    activities: [
      { id: "1", kind: "mirror", title: "Failed to start mirror", deviceId: "HW9", at: 2 },
      { id: "2", kind: "mirror", title: "Mirrored", deviceId: "HW1", at: 1 },
    ],
  });
  await page({ devices: [USB] });
  expect(region("Recent activity")!.textContent).not.toContain("failed");
});
