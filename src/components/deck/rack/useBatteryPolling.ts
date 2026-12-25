import { useEffect } from "react";
import {
  isPermissionGranted,
  requestPermission,
  sendNotification,
} from "@tauri-apps/plugin-notification";
import { getBatteryInfo } from "@/lib/tauri";
import { nextBatteryAlert, type BatteryAlertKind } from "@/lib/batteryAlerts";
import type { BatteryInfo, DeviceInfo } from "@/lib/types";

async function notifyBattery(
  deviceName: string,
  kind: BatteryAlertKind,
  level: number,
): Promise<void> {
  try {
    let granted = await isPermissionGranted();
    if (!granted) {
      const perm = await requestPermission();
      granted = perm === "granted";
    }
    if (!granted) return;
    sendNotification({
      title:
        kind === "low"
          ? `${deviceName}: Battery low (${level}%)`
          : `${deviceName}: Battery full (100%)`,
      body:
        kind === "low"
          ? "Plug in your device to avoid disconnecting."
          : "Device is fully charged.",
    });
  } catch {
    // best-effort notification
  }
}

// What was last seen per phone. Outlives the views and the links, so a remount, a
// reconnect or the other source does not repeat an alert.
const lastBattery = new Map<string, BatteryInfo>();

/** Alerts on a low/full transition of this phone, whether adb or its Companion reported it. */
export function raiseBatteryAlert(dev: DeviceInfo, info: BatteryInfo, enabled: boolean): void {
  const keys = [dev.hw_serial || dev.serial, dev.companion?.deviceId].filter(
    (k): k is string => Boolean(k),
  );
  const prev = keys.map((k) => lastBattery.get(k)).find(Boolean);
  keys.forEach((k) => lastBattery.set(k, info));
  if (!enabled) return;
  const alert = nextBatteryAlert(prev, info);
  if (alert) {
    const name = dev.model || dev.product || dev.companion?.name || dev.serial;
    void notifyBattery(name, alert, info.level ?? 0);
  }
}

/**
 * Polls battery telemetry every 15 s for all online devices and fires
 * optional low/full battery desktop notifications on state transitions.
 */
export function useBatteryPolling(
  devices: DeviceInfo[],
  setBatteryInfo: (serial: string, info: BatteryInfo) => void,
  batteryAlerts: boolean,
): void {
  useEffect(() => {
    let cancelled = false;
    const fetchBatteries = async () => {
      for (const dev of devices) {
        if (dev.state === "device") {
          try {
            const info = await getBatteryInfo(dev.serial);
            if (!cancelled) {
              // A connected Companion reports every change itself.
              if (!dev.companion?.connected) raiseBatteryAlert(dev, info, batteryAlerts);
              setBatteryInfo(dev.serial, info);
            }
          } catch {
            // best-effort
          }
        }
      }
    };

    void fetchBatteries();
    const timer = setInterval(() => void fetchBatteries(), 15000);
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  }, [devices, setBatteryInfo, batteryAlerts]);
}
