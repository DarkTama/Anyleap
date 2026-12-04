import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { useAppStore } from "@/store/useAppStore";
import { syncDevicesAndMigrate } from "./deviceSync";
import { phoneLinkWatch } from "./tauri";
import type { DeviceInfo } from "./types";

interface LinkStatusEvent {
  deviceId: string;
  connected: boolean;
  rttMs: number | null;
}

/** A latency sample applied to the listed devices, so no adb listing is needed for it. */
export function withLatency(devices: DeviceInfo[], deviceId: string, rttMs: number): DeviceInfo[] {
  return devices.map((d) =>
    d.companion?.deviceId === deviceId ? { ...d, companion: { ...d.companion, rttMs } } : d,
  );
}

/**
 * Keeps Companion phones current in the device list, and tells them whether a view that
 * shows their Overview is open.
 */
export function useCompanionEvents(overviewVisible: boolean): void {
  useEffect(() => {
    const relist = () => void syncDevicesAndMigrate(undefined, undefined, { force: true }).catch(() => {});
    const unlisteners = [
      listen<LinkStatusEvent>("phone-link-status", ({ payload }) => {
        if (payload.rttMs === null) return relist();
        const store = useAppStore.getState();
        store.setDevices(withLatency(store.devices, payload.deviceId, payload.rttMs));
      }),
      listen("phone-link-changed", relist),
    ];
    return () => {
      unlisteners.forEach((p) => p.then((un) => un()).catch(() => {}));
    };
  }, []);

  useEffect(() => {
    // Best effort: without the phone link there is nobody to tell.
    void Promise.resolve(phoneLinkWatch(overviewVisible)).catch(() => {});
  }, [overviewVisible]);
}
