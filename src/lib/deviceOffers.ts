/** SPEC-44: what the Devices page offers for one phone, by the paths that work now. */
import {
  findSessionForDevice,
  isCompanionSerial,
  isGenericDeviceLabel,
  isWifiSerial,
  phonePath,
} from "./deviceStatus";
import type { MirrorMode } from "./modeSettings";
import type { DeviceInfo, SavedDevice, SessionInfo } from "./types";

export type CardId = "mirror" | "flex" | "hifi" | "screen" | "camera" | "audio" | "pcSound";
/** What can be running. The view-only screen and PC sound have their own controls. */
export type Running = Exclude<CardId, "screen" | "pcSound">;

export interface PhoneEntry {
  device: DeviceInfo | null;
  saved: SavedDevice | null;
  running: Running[];
}

export type CardState = "start" | "running" | "update" | "connect";

export interface PhoneOffers {
  companion: "connected" | "offline" | "none";
  debugging: "USB" | "Wireless" | "USB and wireless" | "Off" | "Not connected";
  adb: boolean;
  openPhone: boolean;
  /** `connect`: a saved phone adb does not reach now; its start connects first. */
  ready: { id: CardId; state: CardState }[];
  missing: "debugging" | "companion" | "try" | null;
  /** This PC has never been paired with the phone's debugging. */
  neverPaired: boolean;
}

const ORDER: CardId[] = ["mirror", "flex", "hifi", "screen", "camera", "audio", "pcSound"];

export function deviceOffers({ device, saved, running }: PhoneEntry): PhoneOffers {
  const adb = phonePath(device) === "adb";
  const companion = device?.companion;
  const link = Boolean(companion?.connected);
  const debugOff = Boolean(link && companion!.debug && !companion!.debug.wifi_enabled);
  const asked = Boolean(companion?.linkQuestion);

  const cards = new Map<CardId, CardState>();
  if (adb) {
    for (const id of ORDER) if (id !== "screen" && id !== "pcSound") cards.set(id, "start");
  } else if (link) {
    // While the question is open adb may well reach the phone: no second mirror then.
    if (!asked) cards.set("screen", companion!.screen ? "start" : "update");
    cards.set("camera", companion!.camera ? "start" : "update");
  }
  if (link) {
    cards.set("pcSound", companion!.pcSound ? "start" : "update");
  }
  // A reconnect can only work with a known address, and with debugging not off.
  if (!adb && saved?.host && saved.port && !asked && !debugOff) {
    for (const id of ["mirror", "flex", "hifi"] as const) cards.set(id, "connect");
  }
  for (const id of running) cards.set(id, "running");

  const usb = Boolean(device?.transports?.usb ?? (device && !isWifiSerial(device.serial)));
  const debugging = adb
    ? usb
      ? device!.transports?.wifi
        ? "USB and wireless"
        : "USB"
      : "Wireless"
    : debugOff
      ? "Off"
      : "Not connected";

  return {
    companion: companion ? (link ? "connected" : "offline") : "none",
    debugging,
    adb,
    openPhone: adb || link,
    // What works now comes first.
    ready: ORDER.filter((id) => cards.has(id))
      .map((id) => ({ id, state: cards.get(id)! }))
      .sort((a, b) => Number(a.state === "connect") - Number(b.state === "connect")),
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
