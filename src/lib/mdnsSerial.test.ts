import { describe, expect, it } from "vitest";
import {
  dedupeDevices,
  disconnectArgs,
  isWifiSerial,
  migrateSavedDevices,
  resolveDeviceTarget,
} from "./deviceStatus";
import type { DeviceInfo, SavedDevice } from "./types";

const NAMED = "adb-HW1-abc123._adb-tls-connect._tcp";

const live: DeviceInfo = {
  serial: NAMED,
  hw_serial: "HW1",
  state: "device",
  model: "Model",
  product: null,
  transports: { usb: null, wifi: NAMED },
};

// As an earlier version stored it: the service name filed under USB.
const saved: SavedDevice = {
  id: "HW1",
  hw_serial: "HW1",
  label: "My phone",
  host: "192.168.1.5",
  port: 37000,
  lastSerial: "192.168.1.5:37000",
  transports: { usb: NAMED, wifi: "192.168.1.5:37000" },
};

describe("an adb entry named by its mDNS service", () => {
  it("is wireless", () => {
    expect(isWifiSerial(NAMED)).toBe(true);
    expect(isWifiSerial("HW1")).toBe(false);
    expect(dedupeDevices([live])[0].transports).toEqual({ usb: null, wifi: NAMED });
    expect(dedupeDevices([{ ...live, transports: undefined }])[0].transports).toEqual({
      usb: null,
      wifi: NAMED,
    });
    const target = resolveDeviceTarget(NAMED, [live], []);
    expect([target.isWireless, target.hasUsb]).toEqual([true, false]);
  });

  it("is never stored as an address or as a cable", () => {
    const [entry] = migrateSavedDevices([saved], [live]).savedDevices;
    expect(entry.transports).toEqual({ usb: null, wifi: "192.168.1.5:37000" });
    expect(entry.lastSerial).toBe("192.168.1.5:37000");
  });

  it("can be disconnected by name", () => {
    expect(disconnectArgs(NAMED)).toEqual([NAMED, 0]);
    expect(disconnectArgs("192.168.1.5:37000")).toEqual(["192.168.1.5", 37000]);
    expect(disconnectArgs("HW1")).toBeNull();
  });
});
