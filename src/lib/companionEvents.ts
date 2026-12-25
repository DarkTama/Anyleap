import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { applyLinkStatus, type LinkStatusEvent } from "./companionLatency";
import { syncDevicesAndMigrate } from "./deviceSync";
import { phoneLinkWatch } from "./tauri";

/**
 * Keeps Companion phones current in the device list, and tells them whether a view that
 * shows their Overview is open.
 */
export function useCompanionEvents(overviewVisible: boolean): void {
  useEffect(() => {
    const relist = () => void syncDevicesAndMigrate(undefined, undefined, { force: true }).catch(() => {});
    const unlisteners = [
      listen<LinkStatusEvent>("phone-link-status", ({ payload }) => applyLinkStatus(payload, relist)),
      listen("phone-link-changed", relist),
    ];
    return () => {
      unlisteners.forEach((p) => p.then((un) => un()).catch(() => {}));
    };
  }, []);

  useEffect(() => {
    // ponytail: follows `document.hidden` like the adb health check; a tray-hidden window
    // that WebView2 still reports as visible keeps the phones sending every 30 s.
    const tell = () =>
      // Best effort: without the phone link there is nobody to tell.
      void Promise.resolve(phoneLinkWatch(overviewVisible && !document.hidden)).catch(() => {});
    tell();
    document.addEventListener("visibilitychange", tell);
    return () => document.removeEventListener("visibilitychange", tell);
  }, [overviewVisible]);
}
