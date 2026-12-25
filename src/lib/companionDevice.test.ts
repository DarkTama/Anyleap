import { describe, expect, it } from "vitest";
import { dedupeDevices, migrateSavedDevices, resolveDeviceTarget } from "./deviceStatus";
import type { DeviceInfo, SavedDevice } from "./types";

const companionEntry: DeviceInfo = {
  serial: "companion-abc",
  hw_serial: "HW1",
  state: "companion",
  model: "Model",
  product: null,
  transports: { usb: null, wifi: null },
};

const saved: SavedDevice = {
  id: "HW1",
  hw_serial: "HW1",
  label: "My phone",
  host: "192.168.1.5",
  port: 5555,
  lastSerial: "192.168.1.5:5555",
  transports: { usb: null, wifi: "192.168.1.5:5555" },
};

describe("a phone reached only over the Companion", () => {
  it("never counts its stand-in serial as a transport", () => {
    expect(dedupeDevices([companionEntry])[0].transports).toEqual({ usb: null, wifi: null });
    const target = resolveDeviceTarget("HW1", [companionEntry], [saved]);
    expect(target.hasUsb).toBe(false);
    expect(target.isLive).toBe(false);
  });

  it("never stores its stand-in serial on the saved device", () => {
    const [entry] = migrateSavedDevices([saved], [companionEntry]).savedDevices;
    expect(JSON.stringify(entry)).not.toContain("companion-");
    expect(entry.lastSerial).toBe("192.168.1.5:5555");
  });
});
