/** Starting and reconnecting from the Devices page: one way for the cards and the list. */
import {
  adbActionMessage,
  isReconnected,
  isWifiSerial,
  parseHostPort,
  resolveDeviceTarget,
} from "@/lib/deviceStatus";
import { reconnectSavedDevice } from "@/lib/deviceSync";
import { resolveSelectedLaunchSettings } from "@/lib/modeActions";
import type { DisplayMode } from "@/lib/modeSettings";
import { startMirror, stopMirror } from "@/lib/tauri";
import type { SavedDevice } from "@/lib/types";
import { useAppStore } from "@/store/useAppStore";
import { logActivity } from "@/stores/activityStore";

interface Target {
  serial: string;
  saved: SavedDevice | null;
  hwSerial: string | null;
  isLive: boolean;
}

/** Makes `mode` the chosen one and starts it; a saved wireless phone gets one reconnect. */
export async function launchDisplay(mode: DisplayMode, target: Target): Promise<void> {
  const { saved, hwSerial } = target;
  const { setCurrentMode, setError } = useAppStore.getState();
  setCurrentMode(mode);
  setError(null);
  try {
    let serial = target.serial;
    if (!target.isLive && saved) {
      const res = await reconnectSavedDevice(saved, { silent: false });
      if (!isReconnected(res)) return;
      serial = res.serial ?? serial;
      logActivity({
        kind: "device",
        title: `Connected ${saved.label || serial}`,
        detail: serial,
        deviceId: hwSerial ?? undefined,
      });
    }
    try {
      await startMirror(serial, resolveSelectedLaunchSettings());
    } catch (launchError) {
      if (!saved || !isWifiSerial(serial)) throw launchError;
      const res = await reconnectSavedDevice(saved, { silent: false });
      if (!isReconnected(res)) return;
      if (!res.serial) throw launchError;
      await startMirror(res.serial, resolveSelectedLaunchSettings());
    }
  } catch (e) {
    const message = adbActionMessage(e, target.serial);
    setError(message);
    logActivity({
      kind: "mirror",
      title: "Failed to start mirror",
      detail: message,
      deviceId: hwSerial ?? target.serial,
    });
  }
}

/** Stops a session; a camera session sends no end event, so it is dropped here. */
export async function stopSession(sessionId: string, kind: string): Promise<void> {
  await stopMirror(sessionId);
  if (kind === "camera") useAppStore.getState().removeSession(sessionId);
}

/** Reconnects a saved phone, or the wireless address at hand. */
export async function reconnectPhone(target: {
  serial: string | null;
  saved: SavedDevice | null;
  hwSerial: string | null;
}): Promise<void> {
  const { serial, saved, hwSerial } = target;
  const { setError, setSelectedSerial } = useAppStore.getState();
  const address = serial ? parseHostPort(serial) : null;
  const known: SavedDevice | null =
    saved ??
    (serial && (address || (hwSerial && isWifiSerial(serial)))
      ? {
          id: hwSerial ?? serial,
          hw_serial: hwSerial ?? undefined,
          label: serial,
          host: address?.host ?? "",
          port: address?.port ?? 0,
          lastSerial: serial,
        }
      : null);
  if (!known) return;
  setError(null);
  try {
    const res = await reconnectSavedDevice(known, { silent: false });
    if (!isReconnected(res)) return;
    const next = res.serial ?? serial;
    if (next) setSelectedSerial(next);
    logActivity({
      kind: "device",
      title: `Reconnected ${known.label || next || known.host}`,
      detail: next ?? undefined,
      deviceId: res.hwSerial ?? hwSerial ?? undefined,
    });
  } catch (e) {
    setError(String(e));
  }
}

/** Starts `mode` for the selected phone, as the Devices page does: the command palette's way. */
export async function launchSelected(mode: DisplayMode): Promise<void> {
  const { selectedSerial, devices, savedDevices } = useAppStore.getState();
  if (!selectedSerial) return;
  const { activeSerial, saved, hwSerial, isLive } = resolveDeviceTarget(selectedSerial, devices, savedDevices);
  if (activeSerial) await launchDisplay(mode, { serial: activeSerial, saved, hwSerial, isLive });
}
