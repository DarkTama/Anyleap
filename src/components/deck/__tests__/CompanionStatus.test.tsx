import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CompanionInfo, DeviceInfo } from "@/lib/types";

const answer = vi.fn((..._args: unknown[]) => Promise.resolve());
const unpair = vi.fn((..._args: unknown[]) => Promise.resolve());
const show = vi.fn((..._args: unknown[]) => Promise.resolve());

vi.mock("@/lib/tauri", () => ({
  phoneLinkAnswer: (...args: unknown[]) => answer(...args),
  phoneLinkUnpair: (...args: unknown[]) => unpair(...args),
  screenOpen: (...args: unknown[]) => show(...args),
}));
vi.mock("@/lib/deviceSync", () => ({
  syncDevicesAndMigrate: vi.fn(() => Promise.resolve()),
}));

import { CompanionChips, CompanionPanel, latencyBand } from "../CompanionStatus";
import { applyLinkStatus } from "@/lib/companionLatency";
import { useAppStore } from "@/store/useAppStore";

const info: CompanionInfo = {
  deviceId: "abc",
  name: "My phone",
  connected: true,
  rttMs: 12,
  debug: { usb_enabled: false, wifi_enabled: true, adb_notice: false, wifi_port: null, foreign: false },
  foreignAdb: false,
  linkQuestion: null,
};

function device(patch: Partial<DeviceInfo> = {}, companion: Partial<CompanionInfo> = {}): DeviceInfo {
  return {
    serial: "192.168.1.5:5555",
    hw_serial: "HW1",
    state: "device",
    model: "Model",
    product: null,
    transports: { usb: null, wifi: "192.168.1.5:5555" },
    companion: { ...info, ...companion },
    ...patch,
  };
}

const noAdb: Partial<DeviceInfo> = {
  serial: "companion-abc",
  state: "companion",
  transports: { usb: null, wifi: null },
};

const wifiOff = { ...info.debug!, wifi_enabled: false };
const OFF_NOTE = "Wireless debugging is off, turn it on on the phone.";
const WARNING = "Another device is connected to this phone over debugging";

describe("companion status", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    answer.mockClear();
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

  it("shows an adb chip only while adb is connected", () => {
    expect(render(<CompanionChips device={device()} />)).toBe("Companion12 ms · Goodadb · Wireless");
    expect(render(<CompanionChips device={device({ transports: { usb: "U", wifi: null } })} />)).toContain(
      "adb · USB",
    );
    expect(render(<CompanionChips device={device(noAdb, { rttMs: 85 })} />)).toBe("Companion85 ms · Fair");
    expect(render(<CompanionChips device={device(noAdb, { foreignAdb: true })} />)).toContain(
      "Unknown debugger",
    );
    // Offline: no stale latency.
    expect(render(<CompanionChips device={device(noAdb, { connected: false })} />)).toBe(
      "Companion offline",
    );
  });

  it("applies a latency sample without replacing the device list", () => {
    const devices = [device()];
    useAppStore.getState().setDevices(devices);
    const before = useAppStore.getState().devices;
    const relist = vi.fn();
    render(<CompanionChips device={devices[0]} />);
    act(() => applyLinkStatus({ deviceId: "abc", connected: true, rttMs: 200 }, relist));
    expect(container.textContent).toContain("200 ms · Poor");
    expect(useAppStore.getState().devices).toBe(before);
    expect(relist).not.toHaveBeenCalled();
    // A connect or disconnect relists and drops the old sample.
    act(() => applyLinkStatus({ deviceId: "abc", connected: false, rttMs: null }, relist));
    expect(relist).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain("12 ms · Good");
  });

  it("warns while a foreign debugger is reported", () => {
    expect(render(<CompanionPanel device={device()} />)).not.toContain(WARNING);
    expect(render(<CompanionPanel device={device({}, { foreignAdb: true })} />)).toContain(WARNING);
    expect(container.querySelector('[role="alert"]')).not.toBeNull();
  });

  it("notes that wireless debugging is off only for a connected, adb-linked phone", () => {
    const off = render(<CompanionPanel device={device(noAdb, { debug: wifiOff })} />);
    expect(off).toContain(OFF_NOTE);
    // The note replaces the adb card when adb is not connected.
    expect(off).not.toContain("Not connected from this PC");
    expect(render(<CompanionPanel device={device(noAdb)} />)).toContain("Not connected from this PC");
    for (const quiet of [
      device({ ...noAdb, hw_serial: null }, { debug: wifiOff }),
      device(noAdb, { debug: wifiOff, connected: false }),
      device(noAdb, { debug: null }),
    ]) {
      expect(render(<CompanionPanel device={quiet} />)).not.toContain(OFF_NOTE);
    }
  });

  it("says what to do for a phone this PC has not reached over adb", () => {
    const text = render(<CompanionPanel device={device({ ...noAdb, hw_serial: null })} />);
    expect(text).toContain("Companion link");
    expect(text).toContain("Not connected");
    expect(text).toContain("Mirror, Flex and Camera need this PC to connect to the phone over Wireless Debugging. Connect the saved phone under Devices, or use Pair Device.");
  });

  it("offers the view-only screen of a phone that adb does not reach", async () => {
    const text = render(
      <CompanionPanel device={device({ ...noAdb, hw_serial: null }, { screen: true, camera: true })} />,
    );
    expect(text).toContain("View only");
    expect(text).toContain("Mirror with control, and Flex, need this PC to connect to the phone over Wireless Debugging.");
    await click("Show screen");
    expect(show).toHaveBeenCalledWith("abc");
  });

  it("says why the screen could not be opened", async () => {
    show.mockRejectedValueOnce("This phone is not paired");
    render(<CompanionPanel device={device(noAdb, { screen: true })} />);
    await click("Show screen");
    expect(container.querySelector('[role="alert"]')?.textContent).toBe("This phone is not paired");
  });

  it("asks an older Companion to be updated for the screen", () => {
    const text = render(<CompanionPanel device={device(noAdb, { screen: false })} />);
    expect(text).toContain("Update the Companion on the phone to see its screen.");
    expect(text).not.toContain("Show screen");
  });

  it("keeps to today's Mirror when adb reaches the phone, and offers nothing offline", () => {
    for (const d of [
      device({}, { screen: true }),
      device(noAdb, { screen: false, connected: false }),
      device(noAdb, { screen: true, linkQuestion: { hwSerial: "HW1", model: "Model" } }),
    ]) {
      const text = render(<CompanionPanel device={d} />);
      expect(text).not.toContain("Show screen");
      expect(text).not.toContain("see its screen");
    }
  });

  it("asks once whether an adb device is the same phone and sends the answer", async () => {
    const asked = device(noAdb, { linkQuestion: { hwSerial: "HW2", model: "Other Model" } });
    expect(render(<CompanionPanel device={asked} />)).toContain(
      "Is My phone the same phone as Other Model?",
    );
    await click("Same phone");
    expect(answer).toHaveBeenCalledWith("abc", "HW2", true);
    await click("No");
    expect(answer).toHaveBeenLastCalledWith("abc", "HW2", false);
  });

  it("removes an offline pairing after a confirmation", async () => {
    expect(render(<CompanionPanel device={device()} />)).not.toContain("Remove");
    render(<CompanionPanel device={device(noAdb, { connected: false })} />);
    await click("Remove");
    expect(unpair).not.toHaveBeenCalled();
    await click("Remove pairing");
    expect(unpair).toHaveBeenCalledWith("abc");
  });
});
