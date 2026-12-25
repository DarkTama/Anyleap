/** Phones reached only through the Companion (SPEC-35): nothing that needs no adb is shut. */
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const calls: Array<[string, Record<string, unknown> | undefined]> = [];
const listeners = new Map<string, Set<(e: { payload: unknown }) => void>>();
const sent = vi.fn();
const saved = vi.fn<(key: string, name: string) => void>();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
    calls.push([cmd, args]);
    if (cmd === "phone_list_apps" || cmd === "phone_get_conversations") return [];
    throw new Error(`no answer for ${cmd}`);
  }),
  convertFileSrc: (p: string) => p,
}));
vi.mock("@tauri-apps/api/event", () => ({
  emit: vi.fn(async () => {}),
  listen: vi.fn(async (name: string, cb: (e: { payload: unknown }) => void) => {
    const set = listeners.get(name) ?? new Set();
    listeners.set(name, set.add(cb));
    return () => set.delete(cb);
  }),
}));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
}));
vi.mock("@tauri-apps/plugin-notification", () => ({
  isPermissionGranted: vi.fn(async () => true),
  requestPermission: vi.fn(async () => "granted"),
  sendNotification: (n: unknown) => sent(n),
}));
vi.mock("@/lib/settingsStore", async (orig) => ({
  ...(await orig<typeof import("@/lib/settingsStore")>()),
  saveNickname: vi.fn(async (key: string, name: string) => saved(key, name)),
}));

import { useAppStore } from "@/store/useAppStore";
import { usePhoneHubStore } from "@/stores/phoneHubStore";
import { DEFAULT_NOTIFICATION_STORAGE } from "@/lib/notificationStorage";
import { resolveDeviceNickname } from "@/lib/deviceStatus";
import { buildCommands, dndSerial, type CommandPaletteContext } from "@/lib/commandPalette";
import { PhoneView, type PhoneSubTab } from "@/components/phone/PhoneView";
import { GeneralSection } from "@/components/settings/GeneralSection";
import { StudioDeck } from "@/components/deck/StudioDeck";
import { DeviceRack } from "@/components/deck/DeviceRack";
import { usePhoneOverviewListener } from "@/components/deck/phoneOverviewStore";
import type { DeviceInfo, SavedDevice } from "@/lib/types";

const ID = "0123456789abcdef";
const SERIAL = `companion-${ID}`;

function phone(hw: string | null, over: Partial<DeviceInfo> = {}, id = ID): DeviceInfo {
  return {
    serial: `companion-${id}`,
    hw_serial: hw,
    state: "companion",
    model: "Model A",
    product: null,
    transports: { usb: null, wifi: null },
    companion: {
      deviceId: id,
      name: "Test Phone",
      connected: true,
      rttMs: 12,
      debug: null,
      foreignAdb: false,
      linkQuestion: null,
    },
    ...over,
  };
}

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

const render = async (node: ReactNode) => {
  await act(async () => root.render(node));
};

const phoneView = (subTab: PhoneSubTab, selected: string | null = SERIAL) => (
  <PhoneView
    subTab={subTab}
    onSubTabChange={() => {}}
    selectedSerial={selected}
    onSelectSerial={() => {}}
    notifications={[]}
    onRefreshNotifications={() => {}}
  />
);

const options = () =>
  Array.from(container.querySelectorAll("#phone-device-select option")).map((o) => o.textContent);

beforeEach(() => {
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  calls.length = 0;
  listeners.clear();
  sent.mockClear();
  saved.mockClear();
  useAppStore.setState({
    devices: [],
    savedDevices: [],
    sessions: [],
    nicknames: {},
    selectedSerial: null,
    notificationStorage: DEFAULT_NOTIFICATION_STORAGE,
  });
  usePhoneHubStore.setState({ overviewsBySerial: {}, notificationsBySerial: {} });
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

const palette = (over: Partial<CommandPaletteContext>) =>
  buildCommands({
    selectedSerial: SERIAL,
    hasOnlineDevice: false,
    hasActiveSession: false,
    hasCompanion: true,
    ...over,
  } as CommandPaletteContext);

describe.each([
  ["never seen over adb", null],
  ["adb off", "HW1"],
])("Companion-only phone, %s", (_name, hw) => {
  beforeEach(() => {
    useAppStore.setState({ devices: [phone(hw)], savedDevices: hw ? [savedPhone] : [] });
  });

  it("opens every Phone sub-tab", async () => {
    const titles: Record<PhoneSubTab, string> = {
      overview: "Overview",
      messages: "Messages",
      notifications: "Notifications",
      money: "Money",
      gallery: "Gallery",
      apps: "Apps",
    };
    for (const [tab, title] of Object.entries(titles)) {
      await render(phoneView(tab as PhoneSubTab));
      expect(container.querySelector("h1")?.textContent).toContain(title);
      expect(container.textContent).not.toContain("requires a live");
      expect(container.textContent).not.toContain("Companion not connected");
    }
  });

  it("asks for this phone's apps in Settings", async () => {
    await render(<GeneralSection show={() => true} />);
    expect(calls).toContainEqual(["phone_list_apps", { serial: SERIAL, refresh: false }]);
  });

  it("enables Do Not Disturb for the companion serial", () => {
    // A saved phone stays selected under its old adb address.
    const selected = hw ? savedPhone.lastSerial : SERIAL;
    const { devices, savedDevices } = useAppStore.getState();
    expect(dndSerial(selected, devices, savedDevices)).toBe(SERIAL);
    const commands = palette({ selectedSerial: selected });
    expect(commands.find((c) => c.id === "toggle-phone-dnd")?.disabled).toBeUndefined();
    expect(commands.find((c) => c.id === "take-screenshot")?.disabled).toBe(
      "Needs debugging: connect the phone with adb",
    );
  });
});

describe("battery alerts from pushed Overviews", () => {
  function Listener() {
    usePhoneOverviewListener();
    return null;
  }
  const push = async (serial: string, level: number, charging = false) => {
    await act(async () => {
      listeners.get("phone-overview")?.forEach((cb) =>
        cb({ payload: { serial, overview: { battery: { level, charging }, updatedAtMs: 1 } } }),
      );
    });
  };

  it("alerts once per transition and not again after a reconnect", async () => {
    const id = "aaaaaaaaaaaaaaaa";
    useAppStore.setState({ devices: [phone(null, {}, id)] });
    await render(<Listener />);
    await push(`companion-${id}`, 15);
    await push(`companion-${id}`, 14);
    expect(sent).toHaveBeenCalledTimes(1);
    await render(null);
    await render(<Listener />);
    await push(`companion-${id}`, 13);
    expect(sent).toHaveBeenCalledTimes(1);
    expect(usePhoneHubStore.getState().overviewsBySerial[`companion-${id}`]?.battery?.level).toBe(13);
    await push(`companion-${id}`, 100, true);
    expect(sent).toHaveBeenCalledTimes(2);
  });

  it.each([
    ["is on adb too", "device", "bbbbbbbbbbbbbbbb"],
    ["is still listed as offline after a reconnect", "offline", "cccccccccccccccc"],
  ])("alerts for a phone that %s", async (_name, state, id) => {
    useAppStore.setState({ devices: [phone(`HW-${id}`, { state, serial: `USB-${id}` }, id)] });
    await render(<Listener />);
    await push(`USB-${id}`, 10);
    expect(sent).toHaveBeenCalledTimes(1);
  });

  it("leaves a phone with a connected Companion out of the adb alerts", async () => {
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockImplementation(async (cmd) => {
      if (cmd === "get_battery_info") return { level: 10, charging: false };
      throw new Error(`no answer for ${cmd}`);
    });
    const id = "dddddddddddddddd";
    const onAdb = phone("HW4", { state: "device", serial: "USB4" }, id);
    useAppStore.setState({ devices: [onAdb], appPrefs: { ...useAppStore.getState().appPrefs, batteryAlerts: true } });
    await render(<DeviceRack selectedSerial="USB4" onSelectDevice={() => {}} />);
    expect(useAppStore.getState().batteryMap.USB4?.level).toBe(10);
    expect(sent).not.toHaveBeenCalled();
  });
});

describe("nicknames", () => {
  it("keeps a name given before the phone got a hardware serial", () => {
    const onAdb = phone("HW1", { state: "device", serial: "USB1" });
    expect(resolveDeviceNickname({ [SERIAL]: "Desk" }, { device: onAdb })).toBe("Desk");
  });

  it("does not bring the old name back after it is cleared", async () => {
    const onAdb = phone("HW1", { state: "device", serial: "USB1" });
    useAppStore.setState({ devices: [onAdb], nicknames: { [SERIAL]: "Desk" } });
    await render(<DeviceRack selectedSerial="USB1" onSelectDevice={() => {}} />);
    await act(async () =>
      container.querySelector<HTMLButtonElement>('[aria-label="Edit nickname"]')!.click(),
    );
    const input = container.querySelector("input")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(saved).toHaveBeenCalledWith(SERIAL, "");
    expect(resolveDeviceNickname(useAppStore.getState().nicknames, { device: onAdb })).toBeUndefined();
  });

  it("shows a name stored by hardware serial in the Phone dropdown", async () => {
    useAppStore.setState({ devices: [phone("HW1")], nicknames: { HW1: "Desk" } });
    await render(phoneView("overview"));
    expect(options()).toEqual(["Desk"]);
  });

  it("never shows the raw stand-in serial for a disconnected phone", async () => {
    useAppStore.setState({
      devices: [phone(null, { state: "offline" })],
      notificationStorage: { ...DEFAULT_NOTIFICATION_STORAGE, historyEnabled: true },
    });
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockImplementationOnce(async () => [SERIAL, "companion-ffffffffffffffff"]);
    await render(phoneView("notifications", null));
    expect(options()).toEqual(["Test Phone", "Phone"]);
  });
});

describe("wording with no phone", () => {
  it("speaks of the Companion, not of adb", async () => {
    await render(phoneView("overview", null));
    expect(container.textContent).toContain("Open AnyLeap on the phone, or pair it with this PC");
    expect(container.textContent).not.toMatch(/ADB|USB/);
  });
});

describe("Devices tab, phone never seen over adb", () => {
  it("says how to get the adb features and lists the activity", async () => {
    useAppStore.setState({ devices: [phone(null)] });
    await render(<StudioDeck />);
    expect(container.textContent).toContain("Not connected");
    expect(container.textContent).toContain(
      "Mirror, Flex and Camera need this PC to connect to the phone over Wireless Debugging. Connect the saved phone under Devices, or use Pair Device.",
    );
    expect(container.textContent).toContain("No activity yet");
  });
});
