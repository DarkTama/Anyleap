/** SPEC-44: what the Devices page offers for one phone, by the paths that work now. */
import {
  findSessionForDevice,
  isCompanionSerial,
  isGenericDeviceLabel,
  isWifiSerial,
} from "./deviceStatus";
import type { MirrorMode } from "./modeSettings";
import type { DeviceInfo, SavedDevice, SessionInfo } from "./types";

export type CardId = "mirror" | "flex" | "hifi" | "screen" | "camera" | "audio";
/** What can be running. The view-only screen is not: it has a window of its own. */
export type Running = Exclude<CardId, "screen">;

export interface PhoneEntry {
  device: DeviceInfo | null;
  saved: SavedDevice | null;
  running: Running[];
}

export interface PhoneOffers {
  companion: "connected" | "offline" | "none";
  debugging: "USB" | "Wireless" | "USB and wireless" | "Off" | "Not connected";
  adb: boolean;
  openPhone: boolean;
  ready: { id: CardId; state: "start" | "running" | "update" }[];
  missing: "debugging" | "companion" | "try" | null;
  /** This PC has never been paired with the phone's debugging. */
  neverPaired: boolean;
}

const ORDER: CardId[] = ["mirror", "flex", "hifi", "screen", "camera", "audio"];

export function deviceOffers({ device, saved, running }: PhoneEntry): PhoneOffers {
  const adb = device?.state === "device";
  const companion = device?.companion;
  const link = Boolean(companion?.connected);
  const asked = Boolean(companion?.linkQuestion);

  const cards = new Map<CardId, "start" | "running" | "update">();
  if (adb) {
    for (const id of ORDER) if (id !== "screen") cards.set(id, "start");
  } else if (link) {
    // While the question is open adb may well reach the phone: no second mirror then.
    if (!asked) cards.set("screen", companion!.screen ? "start" : "update");
    cards.set("camera", companion!.camera ? "start" : "update");
  }
  for (const id of running) cards.set(id, "running");

  const usb = Boolean(device?.transports?.usb ?? (device && !isWifiSerial(device.serial)));
  const debugging = adb
    ? usb
      ? device!.transports?.wifi
        ? "USB and wireless"
        : "USB"
      : "Wireless"
    : link && companion!.debug && !companion!.debug.wifi_enabled
      ? "Off"
      : "Not connected";

  return {
    companion: companion ? (link ? "connected" : "offline") : "none",
    debugging,
    adb,
    openPhone: adb || link,
    ready: ORDER.filter((id) => cards.has(id)).map((id) => ({ id, state: cards.get(id)! })),
    missing: adb ? (link ? null : "companion") : link ? (asked ? null : "debugging") : "try",
    neverPaired: !adb && !saved && !device?.hw_serial,
  };
}

export interface RunningSession {
  kind: Running;
  /** `null` for Audio only, which is not a mirror session. */
  sessionId: string | null;
}

export function runningOn(
  { device, saved }: Pick<PhoneEntry, "device" | "saved">,
  sessions: SessionInfo[],
  sessionModes: Record<string, MirrorMode>,
  audioPlaying: boolean,
): RunningSession[] {
  // A camera started over the link keeps the stand-in serial after adb comes back.
  const standIn = device?.companion && `companion-${device.companion.deviceId}`;
  const mine = sessions.filter(
    (s) => s.serial === standIn || findSessionForDevice({ device, saved }, [s]),
  );
  const running: RunningSession[] = mine.map((s) => {
    const mode = sessionModes[s.id];
    return {
      // A reloaded window does not know the mode of a session it did not start.
      kind: s.mode === "camera" ? "camera" : mode && mode !== "camera" ? mode : "mirror",
      sessionId: s.id,
    };
  });
  if (audioPlaying) running.push({ kind: "audio", sessionId: null });
  return running;
}

/** The phone's name without a nickname: never an address or a stand-in serial. */
export function phoneName(
  device: DeviceInfo | null,
  saved: SavedDevice | null,
  model?: string | null,
): string {
  const label = saved && !isGenericDeviceLabel(saved.label, saved) ? saved.label : undefined;
  const serial = device?.serial;
  return (
    label ||
    device?.companion?.name ||
    model ||
    device?.model ||
    device?.product ||
    (serial && !isWifiSerial(serial) && !isCompanionSerial(serial) ? serial : "Phone")
  );
}

/** Every id an activity entry of this phone can carry. */
export function phoneIds(device: DeviceInfo | null, saved: SavedDevice | null): Set<string> {
  const deviceId = device?.companion?.deviceId;
  return new Set(
    [
      device?.hw_serial,
      device?.serial,
      device?.transports?.usb,
      device?.transports?.wifi,
      saved?.hw_serial,
      saved?.id,
      saved?.lastSerial,
      deviceId,
      deviceId && `companion-${deviceId}`,
    ].filter((id): id is string => Boolean(id)),
  );
}
