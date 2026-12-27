import { phonePath } from "@/lib/deviceStatus";
import { useEffect } from "react";
import { getBatteryInfo } from "@/lib/tauri";
import type { BatteryInfo, DeviceInfo } from "@/lib/types";

/**
 * Polls battery telemetry every 15 s for all online devices, for the display. Rust raises the
 * low/full alerts (SPEC-38).
 */
export function useBatteryPolling(
  devices: DeviceInfo[],
  setBatteryInfo: (serial: string, info: BatteryInfo) => void,
): void {
  useEffect(() => {
    let cancelled = false;
    const fetchBatteries = async () => {
      for (const dev of devices) {
        if (phonePath(dev) === "adb") {
          try {
            const info = await getBatteryInfo(dev.serial);
            if (!cancelled) setBatteryInfo(dev.serial, info);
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
  }, [devices, setBatteryInfo]);
}
