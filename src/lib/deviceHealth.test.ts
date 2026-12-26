import { describe, it, expect, beforeEach, vi } from "vitest";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...a: unknown[]) => invoke(...a) }));

import { reportDeviceError } from "./deviceHealth";
import { buildRows } from "./deviceStatus";
import type { DeviceInfo, SavedDevice } from "./types";

const saved: SavedDevice = {
  id: "HW1",
  hw_serial: "HW1",
  label: "Phone",
  host: "192.168.0.175",
  port: 37317,
  lastSerial: "192.168.0.175:37317",
  transports: { usb: null, wifi: "192.168.0.175:37317" },
};
const live: DeviceInfo = {
  serial: "192.168.0.175:37317",
  hw_serial: "HW1",
  state: "device",
  model: "TECNO",
  product: "p",
  transports: { usb: null, wifi: "192.168.0.175:37317" },
};
describe("reportDeviceError", () => {
  beforeEach(() => invoke.mockReset());

  it("hands the message and the serial to Rust and answers what Rust answers", async () => {
    invoke.mockResolvedValueOnce(true);
    expect(await reportDeviceError(new Error("device offline"), "10.0.0.1:5555")).toBe(true);
    expect(invoke).toHaveBeenCalledWith("report_device_error", {
      message: "Error: device offline",
      serialHint: "10.0.0.1:5555",
    });
  });

  it("is false when the command fails", async () => {
    invoke.mockRejectedValueOnce("no");
    expect(await reportDeviceError("device offline")).toBe(false);
  });
});

describe("badge state from live list", () => {
  it("shows connected only when the live list has the device", () => {
    expect(buildRows([live], [saved], []).savedRows[0].status).toBe("connected");
    expect(buildRows([], [saved], []).savedRows[0].status).toBe("offline");
    expect(buildRows([{ ...live, state: "offline" }], [saved], []).savedRows[0].status).toBe(
      "offline",
    );
  });
});
