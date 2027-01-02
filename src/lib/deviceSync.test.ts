import { describe, it, expect, beforeEach, vi } from "vitest";

vi.mock("./tauri", () => ({
  listDevices: vi.fn(),
  discoverWireless: vi.fn(),
  reconnectWireless: vi.fn(),
}));

vi.mock("./settingsStore", () => ({
  replaceSavedDevices: vi.fn(async (d) => d),
  replaceNicknames: vi.fn(async (n) => n),
}));

import { useAppStore } from "../store/useAppStore";
import { adbErrorDeduper } from "./adbError";
import {
  applyPhoneReconnect,
  DEVICE_SYNC_COOLDOWN_MS,
  reconnectSavedDevice,
  refreshAndReconnectDevices,
  resetDeviceSyncStateForTest,
  shouldReuseRecentDeviceSync,
  syncDevicesAndMigrate,
} from "./deviceSync";
import { MSG_NEEDS_REPAIR, MSG_UNREACHABLE } from "./deviceStatus";
import { discoverWireless, listDevices, reconnectWireless } from "./tauri";
import type { SavedDevice } from "./types";

describe("deviceSync", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    resetDeviceSyncStateForTest();
    adbErrorDeduper.reset();
    useAppStore.setState({
      devices: [],
      savedDevices: [],
      nicknames: {},
      selectedSerial: null,
      repairNeeded: {},
      error: null,
    });
  });

  it("sequences listDevices before discoverWireless (never concurrent)", async () => {
    const events: string[] = [];
    let listDone = false;

    vi.mocked(listDevices).mockImplementation(async () => {
      events.push("list:start");
      await Promise.resolve();
      listDone = true;
      events.push("list:end");
      return [];
    });

    vi.mocked(discoverWireless).mockImplementation(async () => {
      events.push(`mdns:start(listDone=${listDone})`);
      return [];
    });

    await syncDevicesAndMigrate();

    expect(events).toEqual(["list:start", "list:end", "mdns:start(listDone=true)"]);
  });

  it("coalesces concurrent syncDevicesAndMigrate calls into one in-flight sync", async () => {
    let resolveList!: () => void;
    vi.mocked(listDevices).mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveList = () => resolve([]);
        }),
    );
    vi.mocked(discoverWireless).mockResolvedValue([]);

    const p1 = syncDevicesAndMigrate();
    const p2 = syncDevicesAndMigrate();
    const p3 = syncDevicesAndMigrate();

    expect(listDevices).toHaveBeenCalledTimes(1);
    resolveList();
    await Promise.all([p1, p2, p3]);
    expect(discoverWireless).toHaveBeenCalledTimes(1);
  });

  it("coalesces concurrent refreshAndReconnectDevices calls", async () => {
    let resolveList!: () => void;
    vi.mocked(listDevices).mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveList = () => resolve([]);
        }),
    );
    vi.mocked(discoverWireless).mockResolvedValue([]);

    const r1 = refreshAndReconnectDevices({ silentRepair: true });
    const r2 = refreshAndReconnectDevices({ silentRepair: true });

    expect(listDevices).toHaveBeenCalledTimes(1);
    resolveList();
    await Promise.all([r1, r2]);
    expect(listDevices).toHaveBeenCalledTimes(1);
  });

  it("deduplicates repeated ADB startup/reconnect errors surfaced to UI", async () => {
    const savedA: SavedDevice = {
      id: "hw-a",
      hw_serial: "hw-a",
      label: "Phone A",
      host: "192.168.1.10",
      port: 5555,
      lastSerial: "192.168.1.10:5555",
    };
    const savedB: SavedDevice = {
      id: "hw-b",
      hw_serial: "hw-b",
      label: "Phone B",
      host: "192.168.1.11",
      port: 5555,
      lastSerial: "192.168.1.11:5555",
    };

    const setErrorSpy = vi.spyOn(useAppStore.getState(), "setError");
    useAppStore.setState({ setError: setErrorSpy });

    vi.mocked(reconnectWireless).mockRejectedValue(
      new Error("Could not start ADB server on port 5037. Close any conflicting ADB tool using port 5037 and click Refresh."),
    );

    await Promise.all([
      reconnectSavedDevice(savedA, { silent: false, skipSync: true }),
      reconnectSavedDevice(savedB, { silent: false, skipSync: true }),
    ]);

    expect(setErrorSpy).toHaveBeenCalledTimes(1);
    expect(setErrorSpy.mock.calls[0][0]).toContain("Could not start ADB server on port 5037");
  });

  it("does not ask to pair again while the Companion says wireless debugging is off", async () => {
    const phone = (wifi_enabled: boolean) => ({
      serial: "companion-abc",
      hw_serial: "HW1",
      state: "companion",
      model: "Model",
      product: null,
      companion: {
        deviceId: "abc",
        name: "Phone",
        connected: true,
        rttMs: 5,
        debug: { usb_enabled: false, wifi_enabled, adb_notice: false, wifi_port: null, foreign: false },
        foreignAdb: false,
        linkQuestion: null,
      },
    });
    const saved: SavedDevice = { id: "HW1", hw_serial: "HW1", label: "Phone", host: "10.0.0.2", port: 1, lastSerial: "10.0.0.2:1" };
    vi.mocked(discoverWireless).mockResolvedValue([]);
    vi.mocked(reconnectWireless).mockResolvedValue({
      status: "needs_repair", serial: null, hwSerial: "HW1", host: null, port: null,
      message: MSG_NEEDS_REPAIR,
    });

    useAppStore.setState({ devices: [phone(false)], savedDevices: [saved] });
    await reconnectSavedDevice(saved);
    expect(useAppStore.getState().repairNeeded).toEqual({});
    expect(useAppStore.getState().error).toContain("Wireless debugging is off");

    // With debugging on it stays a pairing problem, until the phone says it was switched off.
    useAppStore.setState({ devices: [phone(true)] });
    await reconnectSavedDevice(saved);
    expect(useAppStore.getState().repairNeeded.HW1).toBe(MSG_NEEDS_REPAIR);
    vi.mocked(listDevices).mockResolvedValue([phone(false)]);
    await syncDevicesAndMigrate(undefined, undefined, { force: true });
    expect(useAppStore.getState().repairNeeded).toEqual({});
  });

  it("shouldReuseRecentDeviceSync enforces cooldown window unless forced", () => {
    expect(shouldReuseRecentDeviceSync(null, 5000)).toBe(false);
    expect(shouldReuseRecentDeviceSync(1000, 1000)).toBe(true);
    expect(shouldReuseRecentDeviceSync(1000, 1000 + DEVICE_SYNC_COOLDOWN_MS - 1)).toBe(true);
    expect(shouldReuseRecentDeviceSync(1000, 1000 + DEVICE_SYNC_COOLDOWN_MS)).toBe(false);
    expect(shouldReuseRecentDeviceSync(1000, 1500, DEVICE_SYNC_COOLDOWN_MS, true)).toBe(false);
  });

  it("debounces back-to-back syncDevicesAndMigrate and refreshAndReconnectDevices within cooldown unless forced", async () => {
    vi.mocked(listDevices).mockResolvedValue([]);
    vi.mocked(discoverWireless).mockResolvedValue([]);

    await syncDevicesAndMigrate();
    await syncDevicesAndMigrate();
    expect(listDevices).toHaveBeenCalledTimes(1);

    await syncDevicesAndMigrate(undefined, undefined, { force: true });
    expect(listDevices).toHaveBeenCalledTimes(2);

    await refreshAndReconnectDevices({ silentRepair: true });
    await refreshAndReconnectDevices({ silentRepair: true });
    expect(listDevices).toHaveBeenCalledTimes(2);

    await refreshAndReconnectDevices({ silentRepair: true, force: true });
    expect(listDevices).toHaveBeenCalledTimes(3);
  });

  describe("unreachable and refused", () => {
    const saved: SavedDevice = {
      id: "HW1", hw_serial: "HW1", label: "Phone", host: "10.0.0.2", port: 1, lastSerial: "10.0.0.2:1",
    };
    const result = (status: "needs_repair" | "unreachable") => ({
      status, serial: null, hwSerial: "HW1", host: null, port: null, message: null,
    });
    const companion = (connected: boolean) => ({
      serial: "companion-abc", hw_serial: "HW1", state: "companion", model: "Model", product: null,
      companion: {
        deviceId: "abc", name: "Phone", connected, rttMs: null, debug: null,
        foreignAdb: false, linkQuestion: null,
      },
    });

    it("says nothing when a background reconnect cannot reach the phone", async () => {
      vi.mocked(reconnectWireless).mockResolvedValue(result("unreachable"));
      await reconnectSavedDevice(saved, { silent: true, skipSync: true });
      expect(useAppStore.getState().repairNeeded).toEqual({});
      expect(useAppStore.getState().error).toBeNull();
    });

    it("tells a user action that the phone is not reachable, without a pairing flag", async () => {
      vi.mocked(reconnectWireless).mockResolvedValue(result("unreachable"));
      const res = await reconnectSavedDevice(saved, { silent: false, skipSync: true });
      expect(res.status).toBe("unreachable");
      expect(useAppStore.getState().error).toBe(MSG_UNREACHABLE);
      expect(useAppStore.getState().repairNeeded).toEqual({});
    });

    it("does not call a failed adb command a pairing problem", async () => {
      vi.mocked(reconnectWireless).mockRejectedValue("adb server did not start");
      const res = await reconnectSavedDevice(saved, { silent: true });
      expect(res.status).toBe("unreachable");
      expect(useAppStore.getState().repairNeeded).toEqual({});
    });

    it("clears a stored flag when the phone's Companion connects after the failed reconnect", async () => {
      useAppStore.setState({ savedDevices: [saved] });
      vi.mocked(reconnectWireless).mockResolvedValue(result("needs_repair"));
      await reconnectSavedDevice(saved, { silent: true, skipSync: true });
      expect(useAppStore.getState().repairNeeded.HW1).toBe(MSG_NEEDS_REPAIR);

      useAppStore.getState().setDevices([companion(false)]);
      expect(useAppStore.getState().repairNeeded.HW1).toBe(MSG_NEEDS_REPAIR);
      useAppStore.getState().setDevices([companion(true)]);
      expect(useAppStore.getState().repairNeeded).toEqual({});
    });

    it("keeps showing a real refusal while the Companion stays connected", async () => {
      useAppStore.setState({ savedDevices: [saved], devices: [companion(true)] });
      vi.mocked(reconnectWireless).mockResolvedValue(result("needs_repair"));
      await reconnectSavedDevice(saved, { silent: true, skipSync: true });
      useAppStore.getState().setDevices([companion(true)]);
      vi.mocked(listDevices).mockResolvedValue([companion(true)]);
      vi.mocked(discoverWireless).mockResolvedValue([]);
      await syncDevicesAndMigrate(undefined, undefined, { force: true });
      expect(useAppStore.getState().repairNeeded.HW1).toBe(MSG_NEEDS_REPAIR);
    });
  });

  describe("a reconnect Rust made", () => {
    const phone: SavedDevice = {
      id: "HW9",
      hw_serial: "HW9",
      label: "Phone",
      host: "10.0.0.9",
      port: 1111,
      lastSerial: "10.0.0.9:1111",
    };
    const answer = {
      status: "reconnected" as const,
      serial: "10.0.0.9:2222",
      host: "10.0.0.9",
      port: 2222,
      hwSerial: "HW9",
      message: null,
    };

    beforeEach(() => {
      useAppStore.setState({ savedDevices: [phone], reconnecting: {} });
      vi.mocked(listDevices).mockResolvedValue([]);
      vi.mocked(discoverWireless).mockResolvedValue([]);
    });

    it("flags the phone from start to end and saves the changed address", async () => {
      await applyPhoneReconnect({ key: "HW9", result: null });
      expect(useAppStore.getState().reconnecting).toEqual({ HW9: true });

      await applyPhoneReconnect({ key: "HW9", result: answer });
      expect(useAppStore.getState().reconnecting).toEqual({});
      expect(useAppStore.getState().savedDevices[0].port).toBe(2222);
      expect(reconnectWireless).not.toHaveBeenCalled();
    });

    it("marks a refused phone and shows no error", async () => {
      await applyPhoneReconnect({ key: "HW9", result: { ...answer, status: "needs_repair" } });
      expect(useAppStore.getState().repairNeeded.HW9).toBe(MSG_NEEDS_REPAIR);
      expect(useAppStore.getState().error).toBeNull();
    });

    it("ends the flag of a phone it does not know", async () => {
      await applyPhoneReconnect({ key: "OTHER", result: null });
      await applyPhoneReconnect({ key: "OTHER", result: answer });
      expect(useAppStore.getState().reconnecting).toEqual({});
      expect(useAppStore.getState().savedDevices).toEqual([phone]);
    });
  });
});
