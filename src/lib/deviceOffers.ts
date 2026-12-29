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

export type CardId = "mirror" | "flex" | "hifi" | "screen" | "camera" | "audio" | "pcSound" | "mic";
/** What can be running. The view-only screen, PC sound and the microphone have their own controls. */
export type Running = Exclude<CardId, "screen" | "pcSound" | "mic">;

/** SPEC-50 §3.6: what the Audio only card says about the phone's Android version. */
export const NOTE_SOUND_ANDROID_OLD = "Sound needs Android 11 or newer. The picture still comes.";
export const NOTE_SOUND_ANDROID_11 = "Android 11 needs the phone unlocked when sound starts.";

function androidMajor(version: string | null | undefined): number | null {
  if (!version) return null;
  const digits = /\d+/.exec(version);
  if (!digits) return null;
  const major = Number.parseInt(digits[0], 10);
  return Number.isFinite(major) ? major : null;
}

/** The note about the phone's Android version on Audio only (Companion only); `null` when 12+. */
export function soundAndroidNote(version: string | null | undefined): string | null {
  const major = androidMajor(version);
  if (major === null) return null;
  if (major <= 10) return NOTE_SOUND_ANDROID_OLD;
  if (major === 11) return NOTE_SOUND_ANDROID_11;
  return null;
}

export interface PhoneEntry {
  device: DeviceInfo | null;
  saved: SavedDevice | null;
  running: Running[];
}

/** `missing`: there is no start now; the note says what the phone lacks. */
export type CardState = "start" | "running" | "update" | "connect" | "missing";

/** One card that can start now. */
export interface Offer {
  id: CardId;
  state: CardState;
  /** Mirror or Flex without `adb`: it opens this PC's own window for it. */
  link?: true;
  /** What this PC would need to do more than the card does. */
  note?: string;
}

export const NOTE_ALLOW = "To control it from here, turn on May control this phone for this PC in the Companion.";
export const NOTE_HELPER = "The phone helper is not running, so this PC can only show the screen.";

/** Which way **Mirror** reaches the phone (SPEC-45 §8): `adb` when it does, else the phone
 * helper when the phone allows it, else only Show screen. */
export type MirrorWay =
  | { via: "adb" }
  | { via: "helper" }
  | { via: "screen"; note?: string }
  | { via: "update" }
  | { via: "none" };

export function mirrorWay(
  adb: boolean,
  companion: DeviceInfo["companion"],
): MirrorWay {
  if (adb) return { via: "adb" };
  // While the question is open adb may well reach the phone: no second mirror then.
  if (!companion?.connected || companion.linkQuestion) return { via: "none" };
  if (!companion.screen) return { via: "update" };
  const control = companion.control;
  // A Companion before protocol 14, or one without the helper in it, says nothing.
  if (!control) return { via: "screen" };
  if (control.allowed && control.helper) return { via: "helper" };
  const note = [!control.helper && NOTE_HELPER, !control.allowed && NOTE_ALLOW].filter(Boolean).join(" ");
  return { via: "screen", note };
}

export const NOTE_FLEX_ALLOW =
  "To use Flex from here, turn on May control this phone for this PC in the Companion.";
export const NOTE_FLEX_HELPER = "The phone helper is not running, so Flex needs debugging here.";

/** Which way **Flex** reaches the phone (SPEC-45 §8): `adb` when it does, else the phone
 * helper when the phone allows it, else what is missing for that. */
export type FlexWay = { via: "adb" } | { via: "helper" } | { via: "missing"; note: string } | { via: "none" };

export function flexWay(adb: boolean, companion: DeviceInfo["companion"]): FlexWay {
  if (adb) return { via: "adb" };
  // A Companion that says nothing of Flex this way is offered nothing of it.
  if (!companion?.connected || companion.linkQuestion || !companion.control?.flex) return { via: "none" };
  const { allowed, helper } = companion.control;
  if (allowed && helper) return { via: "helper" };
  const note = [!helper && NOTE_FLEX_HELPER, !allowed && NOTE_FLEX_ALLOW].filter(Boolean).join(" ");
  return { via: "missing", note };
}

export interface PhoneOffers {
  companion: "connected" | "offline" | "none";
  debugging: "USB" | "Wireless" | "USB and wireless" | "Off" | "Not connected";
  adb: boolean;
  openPhone: boolean;
  /** `connect`: a saved phone adb does not reach now; its start connects first. */
  ready: Offer[];
  missing: "debugging" | "companion" | "try" | null;
  /** This PC has never been paired with the phone's debugging. */
  neverPaired: boolean;
}

const ORDER: CardId[] = ["mirror", "flex", "hifi", "screen", "camera", "audio", "mic", "pcSound"];
const later = (state: CardState) => (state === "connect" ? 1 : state === "missing" ? 2 : 0);

export function deviceOffers({ device, saved, running }: PhoneEntry): PhoneOffers {
  const adb = phonePath(device) === "adb";
  const companion = device?.companion;
  const link = Boolean(companion?.connected);
  const debugOff = Boolean(link && companion!.debug && !companion!.debug.wifi_enabled);
  const asked = Boolean(companion?.linkQuestion);

  const cards = new Map<CardId, Omit<Offer, "id">>();
  if (adb) {
    for (const id of ORDER) {
      if (id !== "screen" && id !== "pcSound" && id !== "mic") cards.set(id, { state: "start" });
    }
  } else if (link) {
    const way = mirrorWay(adb, companion);
    if (way.via === "helper") cards.set("mirror", { state: "start", link: true });
    else if (way.via === "update") cards.set("screen", { state: "update" });
    else if (way.via === "screen") cards.set("screen", { state: "start", note: way.note });
    const flex = flexWay(adb, companion);
    if (flex.via === "helper") cards.set("flex", { state: "start", link: true });
    else if (flex.via === "missing") cards.set("flex", { state: "missing", note: flex.note });
    cards.set("camera", { state: companion!.camera ? "start" : "update" });
    // Audio only through the phone helper (SPEC-50), by the phone's own word.
    if (companion!.control?.sound) cards.set("audio", { state: "start" });
    // The phone's microphone over the Companion (SPEC-51), by the phone's own word.
    if (companion!.control?.mic) cards.set("mic", { state: "start" });
  }
  if (link) {
    cards.set("pcSound", { state: companion!.pcSound ? "start" : "update" });
  }
  // A reconnect can only work with a known address, and with debugging not off.
  if (!adb && saved?.host && saved.port && !asked && !debugOff) {
    for (const id of ["mirror", "flex", "hifi"] as const) {
      // What works without connecting stays.
      if (!cards.get(id)?.link) cards.set(id, { state: "connect", note: cards.get(id)?.note });
    }
  }
  for (const id of running) cards.set(id, { state: "running" });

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
      .map((id) => ({ id, ...cards.get(id)! }))
      .sort((a, b) => later(a.state) - later(b.state)),
    missing: adb ? (link ? null : "companion") : link ? (asked ? null : "debugging") : "try",
    neverPaired: !adb && !saved && !device?.hw_serial,
  };
}

export interface RunningSession {
  kind: Running;
  /** `null` for Audio only and for helper windows, which are not adb sessions. */
  sessionId: string | null;
  /** An open helper Mirror or Flex window, stopped by closing that window. */
  via?: "helper";
}

/** Phones with an open helper Mirror or Flex window (SPEC-45), by Companion device id. */
export interface HelperWindows {
  mirror: string[];
  flex: string[];
}

export function runningOn(
  { device, saved }: Pick<PhoneEntry, "device" | "saved">,
  sessions: SessionInfo[],
  sessionModes: Record<string, MirrorMode>,
  audioPlaying: boolean,
  helperWindows: HelperWindows = { mirror: [], flex: [] },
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
  const companionId = device?.companion?.deviceId;
  if (companionId) {
    for (const kind of ["mirror", "flex"] as const) {
      if (helperWindows[kind].includes(companionId) && !running.some((r) => r.kind === kind)) {
        running.push({ kind, sessionId: null, via: "helper" });
      }
    }
  }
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
