// Shared shapes between the React frontend and the Rust backend.

export type DeviceState =
  | "device"
  | "unauthorized"
  | "offline"
  | "no permissions"
  | "authorizing"
  | "bootloader"
  | "recovery"
  | "sideload"
  /** Reached over the Companion link, not over adb. */
  | "companion"
  | (string & {});

export interface DeviceTransports {
  usb?: string | null;
  wifi?: string | null;
}

export interface DeviceInfo {
  serial: string;
  hw_serial?: string | null;
  state: DeviceState;
  model: string | null;
  product: string | null;
  transports?: DeviceTransports;
  /** Set when a paired Companion is this phone. */
  companion?: CompanionInfo | null;
}

/** What the Companion reports about adb. Field names as on the wire. */
export interface CompanionDebugState {
  usb_enabled: boolean;
  wifi_enabled: boolean;
  adb_notice: boolean;
  wifi_port: number | null;
  foreign: boolean;
}

export interface CompanionInfo {
  deviceId: string;
  name: string;
  connected: boolean;
  rttMs: number | null;
  debug: CompanionDebugState | null;
  foreignAdb: boolean;
  /** Connected, and it can stream the camera (SPEC-42). */
  camera?: boolean;
  /** Connected, and it can show the screen (SPEC-43). */
  screen?: boolean;
  /** Connected, and it can play PC sound (SPEC-48). */
  pcSound?: boolean;
  /** Control through the phone helper (SPEC-45). `null`: offline, or a Companion that cannot
   * be controlled that way. */
  control?: {
    allowed: boolean;
    helper: boolean;
    flex?: boolean;
    sound?: boolean;
    /** This phone can send its microphone over the Companion (SPEC-51). */
    mic?: boolean;
  } | null;
  /** adb could not tell whether this adb device is the same phone: ask once. */
  linkQuestion: { hwSerial: string; model: string } | null;
  /** What the phone lets this PC have; absent while offline or not yet said. */
  rules?: {
    notifications: boolean;
    money: boolean;
    photos: boolean;
    history_days: number | null;
  } | null;
}

/** What the Flex window says about AnyFlex (SPEC-46). */
export type FlexHomeState = "opening" | "missingCompanion" | "refused" | "failed" | "ready";

export interface FlexHomeStateEvent {
  sessionId: string;
  state: FlexHomeState;
}

/** One open app task standing directly on a Flex display (SPEC-47). */
export interface FlexTask {
  task: number;
  package: string;
  front: boolean;
}

/** Result of pressing All apps in the Flex taskbar (SPEC-47). */
export type AllAppsOutcome = "opened" | "openPhoneApps";

/** Processor and memory cost of one app running in Flex (SPEC-47 §3). */
export interface FlexAppLoad {
  package: string;
  cpuPercent: number | null;
  memMb: number | null;
}

/** Snapshot of what a Flex session costs the phone (SPEC-47 §3). */
export interface FlexLoadSample {
  cpuAppsPercent: number | null;
  cpuAnyleapPercent: number | null;
  cpuRestPercent: number | null;
  cpuTotalPercent: number | null;
  memAppsMb: number | null;
  memAnyleapMb: number | null;
  memRestMb: number | null;
  memFreeMb: number | null;
  memTotalMb: number | null;
  apps: FlexAppLoad[];
  anyleapCpuPercent: number | null;
  anyleapMemMb: number | null;
  batteryLevel: number | null;
  batteryStatus: string | null;
  batteryCurrentMa: number | null;
  temperatureC: number | null;
  thermalStatus: string | null;
  memoryWarning: boolean;
  topMemoryApp: string | null;
}

export interface SessionInfo {
  id: string;
  serial: string;
  pid: number;
  started_at: number;
  mode: SessionMode;
  recording_path?: string | null;
  turn_screen_off?: boolean;
  /** Shown in a mirror window of its phone. */
  embedded?: boolean;
  /** An app in its own window that has no window of ours. */
  windowless?: boolean;
}

export type OpenAppOutcome = "flex" | "mirror" | "newWindow";

export interface OpenAppResult {
  outcome: OpenAppOutcome;
  session?: SessionInfo | null;
}

export interface SessionExited {
  id: string;
  serial: string;
  code: number | null;
  signal: number | null;
  last_error: string;
  stderr: string;
}

export type Codec = "h264" | "h265" | "av1";

export type AudioBufferSetting = "auto" | 50 | 100 | 200;

/** The home of the Flex display: AnyLeap's own AnyFlex, or the phone's launcher. */
export type FlexHome = "anyflex" | "phone";

export interface CoreSettings {
  maxSize: number; // --max-size; 0 = native
  videoBitRate: number; // bits/sec
  maxFps: number;
  videoCodec: Codec;
  stayAwake: boolean;
  turnScreenOff: boolean;
  fullscreen: boolean;
  showTouches: boolean;
  noAudio: boolean;
  noControl: boolean;
  noKeyboardIme: boolean;
  flexDisplay: boolean; // --new-display + --flex-display (Android 10+)
  flexDisplaySize: string; // empty = auto (main display size), or "WxH/dpi"
  noWindowAspectRatioLock: boolean; // --no-window-aspect-ratio-lock
  renderFit: "letterbox" | "unscaled" | "stretched"; // --render-fit
  embedded?: boolean; // Win32 embedded mirror container mode
  hideVirtualTaskbar?: boolean; // --no-vd-system-decorations (phone's own home only)
  flexHome?: FlexHome; // AnyFlex (default) or the phone's own home on the Flex display
  audioBuffer?: AudioBufferSetting; // --audio-buffer (default "auto")
  /** SPEC-29: not a scrcpy flag. Passed to `start_mirror` as `secure_detection`. */
  secureDetection?: boolean;
  /** SPEC-29: not a scrcpy flag. Passed to `start_mirror` as `wake_on_secure`. */
  wakeOnSecure?: boolean;
  restoreLauncherAfterFlex?: boolean; // restore phone home launcher after Flex ends
  keepFlexOn?: boolean; // Flex display stays on while the phone is locked
  showTaskbar?: boolean; // Show the Flex taskbar below the picture (SPEC-47)
  keepMirrorOnPowerPress?: boolean; // Mirror mode: wake + screen-off when phone power is pressed
}

/** Named quality bundles. The UI shows them per mode as Smooth / Balanced / Sharp / Maximum. */
export type QualityBundleId = "low" | "medium" | "high" | "highest";

/** The fidelity/performance knobs a quality bundle controls. */
export type PresetVideo = Pick<
  CoreSettings,
  "maxSize" | "videoBitRate" | "maxFps" | "videoCodec"
>;

export const PRESET_BUNDLES: Record<QualityBundleId, PresetVideo> = {
  low: { maxSize: 800, videoBitRate: 2_000_000, maxFps: 30, videoCodec: "h264" },
  medium: { maxSize: 1280, videoBitRate: 8_000_000, maxFps: 60, videoCodec: "h264" },
  high: { maxSize: 1600, videoBitRate: 16_000_000, maxFps: 60, videoCodec: "h265" },
  highest: { maxSize: 0, videoBitRate: 30_000_000, maxFps: 60, videoCodec: "h265" },
};

export const DEFAULT_SETTINGS: CoreSettings = {
  ...PRESET_BUNDLES.medium,
  stayAwake: true,
  turnScreenOff: false,
  fullscreen: false,
  showTouches: false,
  noAudio: false,
  noControl: false,
  noKeyboardIme: false,
  flexDisplay: false,
  flexDisplaySize: "",
  noWindowAspectRatioLock: false,
  renderFit: "letterbox",
  embedded: false,
  hideVirtualTaskbar: false,
  flexHome: "anyflex",
  audioBuffer: "auto",
  secureDetection: true,
  wakeOnSecure: true,
  restoreLauncherAfterFlex: true,
  keepFlexOn: true,
  showTaskbar: true,
  keepMirrorOnPowerPress: true,
};

// --- Wireless (M2) ---

export interface MdnsService {
  name: string;
  serviceType: string; // "_adb-tls-pairing._tcp" | "_adb-tls-connect._tcp" | "_adb._tcp"
  host: string;
  port: number;
  hwSerial?: string | null;
}

export interface SavedDevice {
  id: string; // hw_serial when resolved, else legacy host / host:port
  hw_serial?: string | null;
  label: string;
  host: string;
  port: number; // last-known connect port
  lastSerial: string; // last-known adb serial ("host:port" or usb serial)
  transports?: DeviceTransports;
}

export interface ReconnectTarget {
  hwSerial?: string | null;
  host: string;
  port: number;
}

export interface ReconnectResult {
  status: "already_connected" | "reconnected" | "needs_repair" | "unreachable";
  serial?: string | null;
  hwSerial?: string | null;
  host?: string | null;
  port?: number | null;
  message?: string | null;
}

export interface MirrorRect {
  x: number;
  y: number;
  width: number;
  height: number;
  minimized: boolean;
  workLeft: number;
  workTop: number;
  workRight: number;
  workBottom: number;
  clientX: number;
  clientY: number;
  clientWidth: number;
  clientHeight: number;
  foreground: string;
}

export type DeviceNicknames = Record<string, string>;

export interface BatteryInfo {
  level: number | null;
  charging: boolean;
}

export interface PcSoundState {
  deviceId: string;
  state: "idle" | "asking" | "live" | "lost" | "ended";
  alsoPlayOnPc: boolean;
  pcSpeakers: "muted" | "unmuted" | "unsupported";
  /** SPEC-49: "virtual" (Windows output device) or "all_pc"; empty when idle. */
  mode?: "virtual" | "all_pc" | "";
  why: string | null;
}

export interface CameraDeviceOption {
  id: string;
  facing: "back" | "front" | "external" | "unknown";
  resolution: string;
  fps: number[];
  zoomRange?: [number, number];
  sizes?: string[];
  /** Over the link: the ratio of an ultrawide entry. */
  zoom?: number;
  /** Over the link: whether this camera has a torch. */
  torch?: boolean;
  /** Over the link: sizes that reach 60 frames a second although `fps` ends below. */
  highSpeed?: string[];
}

export interface CameraSettings {
  facing: "back" | "front" | "external";
  cameraId?: string;
  size?: string;
  fps?: number;
  highSpeed?: boolean;
  torch?: boolean;
  noAudio?: boolean;
  embedded?: boolean;
  orientation?: string;
  videoBitRate?: number;
  videoBuffer?: number;
  virtualCamera?: boolean;
  mirrorHorizontal?: boolean;
  fitMode?: "fill" | "fit";
  zoom?: number;
  panX?: number;
  panY?: number;
}

export interface VcamStatus {
  supported: boolean;
  registered: boolean;
  active: boolean;
  enumerable: boolean;
  inUse: boolean;
  paused: boolean;
  consumerCount: number;
  state: string;
  /** Set when the phone records slower than it was asked to. */
  loweredFps?: number | null;
  lastError: string | null;
  dllPath: string | null;
}

export type SessionMode = "display" | "camera";

export interface DeviceDetails {
  manufacturer: string;
  model: string;
  androidVersion: string;
  sdk: number;
  connection: "usb" | "wifi";
}

export type DoctorStatus = "pass" | "warn" | "fail" | "skip";

export interface DoctorCheck {
  id: string;
  label: string;
  status: DoctorStatus;
  detail: string;
  fixHint: string | null;
}

// --- Phone Tab (SPEC-21) ---

export interface PhoneNotification {
  key: string;
  package: string;
  app_label?: string | null;
  title: string;
  text: string;
  posted_unix: number;
  dismissable?: boolean;
}
