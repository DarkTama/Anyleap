import type { ScreenInput } from "./screenInput";
import type { FlexFollow, FlexWant } from "./flexLink";
import type { MirrorWantWire } from "./mirrorWant";
import { Channel, invoke } from "@tauri-apps/api/core";
import { resolveSelectedLaunchSettings, selectedPreset } from "@/lib/modeActions";
import type { ScrollConfigPayload, ScrollStyle } from "@/lib/modeSettings";
import { emit, listen, type EventCallback, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  AudioBufferSetting,
  CameraDeviceOption,
  CameraSettings,
  CoreSettings,
  DeviceDetails,
  DeviceInfo,
  DoctorCheck,
  MdnsService,
  OpenAppResult,
  MirrorRect,
  PcSoundState,
  ReconnectResult,
  ReconnectTarget,
  SessionExited,
  SessionInfo,
  FlexHomeState,
  FlexHomeStateEvent,
  FlexTask,
  AllAppsOutcome,
  FlexLoadSample,
} from "./types";

// --- Commands ---

/** SPEC-49: Windows virtual output driver state. */
export interface SarStatus {
  installed: boolean;
  accessible: boolean;
}

export const getSarStatus = () => invoke<SarStatus>("get_sar_status");

export const listDevices = () => invoke<DeviceInfo[]>("list_devices");

export const startMirror = async (serial: string, settings: CoreSettings) => {
  const info = await invoke<SessionInfo>("start_mirror", {
    serial,
    settings,
    // SPEC-29: additive optional fields; the backend defaults both to true.
    secureDetection: settings.secureDetection ?? true,
    wakeOnSecure: settings.wakeOnSecure ?? true,
    // SPEC-38: Rust opens the session's window and keeps this for it.
    preset: selectedPreset(),
  });
  if (settings.flexDisplay) void showFlexSecureWarningOnce();
  return info;
};

/** SPEC-29 §7.4: first Flex session only; shown on the Transfer Bar notice path. */
async function showFlexSecureWarningOnce(): Promise<void> {
  try {
    const [{ getSharedStore }, { takeFlexSecureWarning, FLEX_SECURE_WARNING_TEXT }] =
      await Promise.all([import("./settingsStore"), import("./flexWarning")]);
    if (!(await takeFlexSecureWarning(await getSharedStore()))) return;
    await emit("kvm-continuity-notice", { text: FLEX_SECURE_WARNING_TEXT, minDurationMs: 8000 });
  } catch {
    /* the warning is best effort */
  }
}

export interface ScreenPowerEvent {
  serial: string;
  off: boolean;
}

export const onScreenPower = (cb: EventCallback<ScreenPowerEvent>): Promise<UnlistenFn> =>
  listen<ScreenPowerEvent>("screen-power", cb);

export interface SecureStateEvent {
  serial: string;
  secureFocused: boolean;
  keyguardShowing: boolean;
  focusedDisplayId: number | null;
}

export const onSecureState = (cb: EventCallback<SecureStateEvent>): Promise<UnlistenFn> =>
  listen<SecureStateEvent>("secure-state", cb);

export const stopMirror = (sessionId: string) =>
  invoke<void>("stop_mirror", { sessionId });

export const listSessions = () => invoke<SessionInfo[]>("list_sessions");

// --- Events ---

export const onSessionStarted = (cb: EventCallback<SessionInfo>): Promise<UnlistenFn> =>
  listen<SessionInfo>("session-started", cb);

export const onSessionExited = (cb: EventCallback<SessionExited>): Promise<UnlistenFn> =>
  listen<SessionExited>("session-exited", cb);

export const onSessionReplaced = (cb: EventCallback<string>): Promise<UnlistenFn> =>
  listen<string>("session-replaced", cb);

/** SPEC-46: what the Flex window says about AnyFlex for a session. */
export const flexHomeState = (sessionId: string) =>
  invoke<FlexHomeState | null>("flex_home_state", { sessionId });

export const onFlexHomeState = (cb: EventCallback<FlexHomeStateEvent>): Promise<UnlistenFn> =>
  listen<FlexHomeStateEvent>("flex-home-state", cb);

/** SPEC-47: session-scoped Flex taskbar commands. */
export const flexListTasks = (sessionId: string) =>
  invoke<FlexTask[]>("flex_list_tasks", { sessionId });

export const flexSwitchTask = (sessionId: string, task: number) =>
  invoke<void>("flex_switch_task", { sessionId, task });

export const flexCloseTask = (sessionId: string, task: number) =>
  invoke<FlexTask[]>("flex_close_task", { sessionId, task });

export const flexGoHome = (sessionId: string) =>
  invoke<void>("flex_go_home", { sessionId });

export const flexAllApps = (sessionId: string) =>
  invoke<AllAppsOutcome>("flex_all_apps", { sessionId });

/** `null` = nothing was read: the phone is locked, asleep or its state unknown. */
export const flexLoadSample = (sessionId: string, includeMemory: boolean) =>
  invoke<FlexLoadSample | null>("flex_load_sample", { sessionId, includeMemory });

export const setFlexLoadPanelOpen = (
  windowLabel: string,
  open: boolean,
  panelWidthPx: number,
) =>
  invoke<boolean>("set_flex_load_panel_open", {
    windowLabel,
    open,
    panelWidthPx,
  });

export const setFlexLoadPanelSize = (windowLabel: string, widthPx: number, heightPx: number) =>
  invoke<void>("set_flex_load_panel_size", { windowLabel, widthPx, heightPx });

export const setFlexTaskbarHeight = (windowLabel: string, heightPx: number) =>
  invoke<void>("set_flex_taskbar_height", { windowLabel, heightPx });

export interface SessionRestarting {
  id: string;
  serial: string;
  reason: string;
  embedded?: boolean;
}

export const onSessionRestarting = (cb: EventCallback<SessionRestarting>): Promise<UnlistenFn> =>
  listen<SessionRestarting>("session-restarting", cb);

export interface MirrorClipboardImageResult {
  serial: string;
  dest?: string;
  error?: string;
}

export const onMirrorClipboardImageResult = (
  cb: EventCallback<MirrorClipboardImageResult>,
): Promise<UnlistenFn> =>
  listen<MirrorClipboardImageResult>("mirror-clipboard-image-result", cb);

export interface MirrorScrollStep {
  serial: string;
  delta: 1 | -1;
}

export const onMirrorScrollStep = (
  cb: EventCallback<MirrorScrollStep>,
): Promise<UnlistenFn> => listen<MirrorScrollStep>("mirror-scroll-step", cb);

export const showMainWindow = () => invoke<void>("show_main_window");

/** Hides the main window to the tray; its scripts keep running with less memory. */
export const hideMainWindow = () => invoke<void>("hide_main_window");

export interface AutostartState {
  /** The Windows `Run` entry exists and starts this exe. */
  enabled: boolean;
  disabledByWindows: boolean;
}
export const autostartState = () => invoke<AutostartState>("autostart_state");
export const autostartSet = (on: boolean) => invoke<AutostartState>("autostart_set", { on });
/** Before an update the user asked for: the restarted app shows its window. */
export const showOnNextStart = () => invoke<void>("show_on_next_start");

export interface MirrorNoticeEvent {
  serial: string;
  text: string;
}

export const onMirrorNotice = (cb: EventCallback<MirrorNoticeEvent>): Promise<UnlistenFn> =>
  listen<MirrorNoticeEvent>("mirror-notice", cb);

// --- Wireless (M2) ---

export const discoverWireless = () => invoke<MdnsService[]>("discover_wireless");

export const pairDevice = (host: string, port: number, code: string) =>
  invoke<string>("pair_device", { host, port, code });

export const connectDevice = (host: string, port: number) =>
  invoke<string>("connect_device", { host, port });

export const reconnectWireless = (target: ReconnectTarget) =>
  invoke<ReconnectResult>("reconnect_wireless", { target });

export const disconnectDevice = (host: string, port: number) =>
  invoke<void>("disconnect_device", { host, port });

// --- Control (M4) ---

export const sendKeyevent = (serial: string, keycode: number, sessionId?: string) =>
  invoke<void>("send_keyevent", { serial, keycode, sessionId });

export const openNotifications = (serial: string) =>
  invoke<void>("open_notifications", { serial });

export const restartWithScreenOff = (serial: string, off: boolean, sessionId?: string) =>
  invoke<SessionInfo>("restart_with_screen_off", { serial, off, sessionId });

export const restartWithAudioBuffer = (
  serial: string,
  audioBuffer: AudioBufferSetting,
  sessionId?: string,
) =>
  invoke<SessionInfo | null>("restart_with_audio_buffer", { serial, audioBuffer, sessionId });

export const mirrorRect = (title: string) =>
  invoke<MirrorRect | null>("mirror_rect", { title });

export const toggleDeviceOrientation = (serial: string) =>
  invoke<string>("toggle_device_orientation", { serial });

export const toggleFlexOrientation = (serial: string, sessionId?: string) =>
  invoke<string>("toggle_flex_orientation", { serial, sessionId });

export const setWheelSwipe = (serial: string, enabled: boolean) =>
  invoke<void>("set_wheel_swipe", { serial, enabled });

export const setScrollFeel = (serial: string, config: ScrollConfigPayload) =>
  invoke<number | null>("set_scroll_feel", { serial, config });

export const getScrollMultiplier = (serial: string) =>
  invoke<number | null>("get_scroll_multiplier", { serial });

export const getScrollStyle = (serial: string) =>
  invoke<ScrollStyle | null>("get_scroll_style", { serial });

// --- Camera ---

export const listDeviceCameras = (serial: string) =>
  invoke<CameraDeviceOption[]>("list_device_cameras", { serial });

export const startCameraMirror = (serial: string, settings: CameraSettings) =>
  invoke<SessionInfo>("start_camera_mirror", { serial, settings });

export type CameraAction =
  | "torch_on"
  | "torch_off"
  | "zoom_in"
  | "zoom_out"
  | "rotate"
  | "rotate_cw"
  | "rotate_ccw";

export const sendCameraShortcut = (serial: string, action: CameraAction, sessionId?: string) =>
  invoke<void>("send_camera_shortcut", { serial, action, sessionId });

export const getVcamStatus = () =>
  invoke<import("./types").VcamStatus>("get_vcam_status");

export const registerVcam = () =>
  invoke<import("./types").VcamStatus>("register_vcam");

export const unregisterVcam = () =>
  invoke<import("./types").VcamStatus>("unregister_vcam");

export const startVcamTest = () =>
  invoke<import("./types").VcamStatus>("start_vcam_test");

export const stopVcam = () =>
  invoke<import("./types").VcamStatus>("stop_vcam");

export const setVcamMirror = (enabled: boolean) =>
  invoke<void>("set_vcam_mirror", { enabled });

export const setVcamFraming = (params: {
  rotationDeg: number;
  mirrorHorizontal: boolean;
  fitMode: "fill" | "fit";
  zoom: number;
  panX: number;
  panY: number;
}) => invoke<void>("set_vcam_framing", params);

export const setVcamPaused = (paused: boolean) =>
  invoke<import("./types").VcamStatus>("set_vcam_paused", { paused });

/** Has the preview's pictures pushed (see `previewFrame.ts`); the answer is the id to stop with. */
export function vcamPreviewWatch(onPicture: (picture: ArrayBuffer | number[]) => void) {
  const channel = new Channel<ArrayBuffer | number[]>();
  channel.onmessage = onPicture;
  return invoke<number>("vcam_preview_watch", { channel });
}

export const vcamPreviewUnwatch = (id: number) =>
  invoke<void>("vcam_preview_unwatch", { id });

/** How many pictures of this watch are drawn: nothing new comes while two are not. */
export const vcamPreviewDrawn = (count: number) =>
  invoke<void>("vcam_preview_drawn", { count });

export const captureVcamPhoto = () =>
  invoke<string>("capture_vcam_photo");

export const updateVcamSettings = (settings: import("./types").CameraSettings) =>
  invoke<void>("update_vcam_settings", { settings });

// --- Embedded Mirror (SPEC-06) ---

export const embedMirror = (windowLabel: string, serial: string) =>
  invoke<void>("embed_mirror", { windowLabel, serial });

export const resizeEmbeddedMirror = (
  windowLabel: string,
  serial: string,
  width: number,
  height: number,
  x?: number,
  y?: number,
) =>
  invoke<void>("resize_embedded_mirror", {
    windowLabel,
    serial,
    width,
    height,
    x,
    y,
  });

export interface OverlayHoleRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export const setMirrorOverlayHole = (rect: OverlayHoleRect | null) =>
  invoke<void>("set_mirror_overlay_hole", { rect });

export const focusEmbeddedMirror = () => invoke<void>("focus_embedded_mirror");

export const resetDeviceDisplay = (serial: string) =>
  invoke<void>("reset_device_display", { serial });
// --- Extra mirroring features (SPEC-07) ---

export const handleDroppedFiles = (serial: string, paths: string[]) =>
  invoke<string>("handle_dropped_files", { serial, paths });

export const listInstalledApps = (serial: string) =>
  invoke<string[]>("list_installed_apps", { serial });

export const launchApp = (serial: string, packageName: string) =>
  invoke<void>("launch_app", { serial, packageName });

export const takeScreenshot = (serial: string) =>
  invoke<number[]>("take_screenshot", { serial });

export interface PullResult {
  savedPath: string;
  fallbackFrom: string | null;
}

export const saveScreenshot = (serial: string, destFile?: string | null) =>
  invoke<PullResult>("save_screenshot", { serial, destFile: destFile ?? null });

/** Saves a PNG frame captured on this PC from a helper-backed screen window (no adb). */
export const saveFrameScreenshot = (bytes: Uint8Array, label: string) =>
  invoke<PullResult>("save_frame_screenshot", bytes, {
    headers: { "x-screen-label": label },
  });

/** Saves a WebM recording captured on this PC from a helper-backed screen window (no adb). */
export const saveFrameRecording = (bytes: Uint8Array, label: string) =>
  invoke<PullResult>("save_frame_recording", bytes, {
    headers: { "x-screen-label": label },
  });

export const getSystemResolution = () =>
  invoke<[number, number]>("get_system_resolution");

export const pushClipboardImage = (serial: string, imageBytes: number[], filename?: string) =>
  invoke<string>("push_clipboard_image", { serial, imageBytes, filename });

export const getBatteryInfo = (serial: string) =>
  invoke<{ level: number | null; charging: boolean }>("get_battery_info", { serial });

export const getDeviceDetails = (serial: string) =>
  invoke<DeviceDetails>("get_device_details", { serial });

export const runConnectionDoctor = (serial?: string | null) =>
  invoke<DoctorCheck[]>("run_connection_doctor", { serial: serial ?? null });

// --- Phone Tab (SPEC-21) ---








// --- ADB Quick Actions Pack (SPEC-20) ---

export const openUrlOnDevice = (serial: string, url: string) =>
  invoke<void>("open_url_on_device", { serial, url });

export const launchAppWindow = (
  serial: string,
  packageName: string,
  settings: CoreSettings = resolveSelectedLaunchSettings(),
) => invoke<OpenAppResult>("launch_app_window", {
  serial,
  package: packageName,
  settings,
  preset: selectedPreset(),
});



export const startRecording = (serial: string, sessionId?: string) =>
  invoke<SessionInfo>("start_recording", { serial, sessionId });

export const stopRecording = (serial: string, sessionId?: string) =>
  invoke<SessionInfo>("stop_recording", { serial, sessionId });

export const placeCall = (serial: string, number: string) =>
  invoke<string>("place_call", { serial, number });

export const endCall = (serial: string, sessionId?: string) =>
  invoke<void>("end_call", { serial, sessionId });

export const getCallActive = (serial: string) =>
  invoke<boolean>("get_call_active", { serial });

// --- Transfer Folders (SPEC-31) ---

export interface DefaultTransferFolders {
  defaultReceiveDir: string;
  defaultPhoneUploadDir: string;
}

export const setTransferFoldersConfig = (
  receiveDir: string | null,
  phoneUploadDir: string,
) => invoke<void>("set_transfer_folders", { receiveDir, phoneUploadDir });

export const getDefaultTransferFolders = () =>
  invoke<DefaultTransferFolders>("get_default_transfer_folders");

// --- SPEC-35 ---
export interface PhonePairingInfo {
  pin: string;
  shortCode: string;
  qrUri: string;
  expiresAtMs: number;
}

export interface PhoneLinkPhone {
  deviceId: string;
  name: string;
  connected: boolean;
}

export const phoneLinkStartPairing = () => invoke<PhonePairingInfo>("phone_link_start_pairing");
export const phoneLinkCancelPairing = () => invoke<void>("phone_link_cancel_pairing");
export const phoneLinkListPhones = () => invoke<PhoneLinkPhone[]>("phone_link_list_phones");
export const phoneLinkCurrentPin = () => invoke<string | null>("phone_link_current_pin");
export const phoneLinkUnpair = (deviceId: string) =>
  invoke<void>("phone_link_unpair", { deviceId });
export const phoneLinkWatch = (overview: boolean) =>
  invoke<void>("phone_link_watch", { overview });
export const phoneLinkDismiss = (serial: string, key: string) =>
  invoke<void>("phone_link_dismiss", { serial, key });
export const phoneLinkReply = (serial: string, conversationKey: string, text: string) =>
  invoke<void>("phone_link_reply", { serial, conversationKey, text });
export const phoneLinkAnswer = (deviceId: string, hwSerial: string, same: boolean) =>
  invoke<void>("phone_link_answer", { deviceId, hwSerial, same });
export interface ForwardingApp {
  package: string;
  label: string;
  forwarded: boolean;
}

/** The phone's last known forwarding list, for any alias of a paired phone. */
export interface CompanionSettings {
  apps: ForwardingApp[];
  /** This PC may change the list. False while the phone is offline. */
  canManage: boolean;
  connected: boolean;
}

/** `null`: not a paired phone, or it has sent no list yet. */
export const phoneLinkSettings = (serial: string) =>
  invoke<CompanionSettings | null>("phone_link_settings", { serial });
export const phoneLinkSetForwarding = (serial: string, pkg: string, forwarded: boolean) =>
  invoke<void>("phone_link_set_forwarding", { serial, package: pkg, forwarded });

/** One Money source on the phone: the same fields as this PC's own. */
export interface PhoneMoneySource {
  id: string;
  type: "bank" | "ewallet" | "paylater" | "credit_card";
  ruleTemplate: string;
  enabled: boolean;
  label?: string | null;
}

/** What the Money sources card shows, from the phone's last Money settings. */
export interface PhoneMoneySources {
  /** Apps with at least one source. */
  apps: Array<{ package: string; label: string; sources: PhoneMoneySource[] }>;
  /** Every app on the phone, to add a source to. */
  phoneApps: Array<{ package: string; label: string }>;
  captureOn: boolean;
  /** This PC may change the sources. False while the phone is offline. */
  canManage: boolean;
  connected: boolean;
}

/** How a copy of this PC's sources to the phone went. */
export interface MoneySourcesCopyReport {
  /** Apps whose sources the phone took. */
  copied: number;
  /** Apps of this PC that the phone does not have (packages). */
  missing: string[];
  /** Why it stopped before the end, if it did. */
  stopped: string | null;
}

/** `null`: not a paired phone, or it sent no Money settings (too old for Money). */
export const phoneLinkMoneySources = (serial: string) =>
  invoke<PhoneMoneySources | null>("phone_link_money_sources", { serial });
/** Replace the sources of one app. Nothing changes here until the phone's next settings. */
export const phoneLinkSetMoneySources = (
  serial: string,
  pkg: string,
  sources: PhoneMoneySource[],
) => invoke<void>("phone_link_set_money_sources", { serial, package: pkg, sources });
export const phoneLinkCopyMoneySources = (serial: string) =>
  invoke<MoneySourcesCopyReport>("phone_link_copy_money_sources", { serial });
/** The apps the connected phones read for Money now. */
export const phoneLinkMoneyCovered = () => invoke<string[]>("phone_link_money_covered");

/** The phone's last reported Do Not Disturb state. */
export interface CompanionDnd {
  on: boolean;
  /** The phone lets AnyLeap switch it (notification access granted). */
  canSet: boolean;
  connected: boolean;
}

/** `null`: not a paired phone, or it has not reported yet. */
export const phoneLinkDnd = (serial: string) =>
  invoke<CompanionDnd | null>("phone_link_dnd", { serial });
/** `asked_on_phone`: Android only lets the user end it; the phone was asked to show the setting. */
export const phoneLinkSetDnd = (serial: string, on: boolean) =>
  invoke<"done" | "asked_on_phone">("phone_link_set_dnd", { serial, on });

/** What a phone has of the Companion (over adb, else as it told), next to what this build brings. */
export type InstallState =
  | { state: "noPackage" }
  | { state: "missing"; bundled: string }
  | { state: "outdated"; installed: string; bundled: string }
  | { state: "current"; installed: string }
  /** An install for this phone is running now (started here, perhaps from another view). */
  | { state: "installing" }
  | { state: "newer"; installed: string; bundled: string }
  | { state: "unsupported"; why: "abi" | "android" };

/** The class of a failed install; the phone's own text never reaches the screen. */
export type InstallError =
  | "signature"
  | "storage"
  | "refused"
  | "timeout"
  | "disconnected"
  | "busy"
  | "failed";

export const phoneLinkInstallState = (serial: string) =>
  invoke<InstallState>("phone_link_install_state", { serial });
export const phoneLinkInstallCompanion = (serial: string) =>
  invoke<InstallState>("phone_link_install_companion", { serial });
export const phoneLinkOpenCompanion = (serial: string) =>
  invoke<void>("phone_link_open_companion", { serial });
// --- end SPEC-35 ---

/** Sending files to a phone over the Companion (SPEC-35 Phase 4). */
export interface OutgoingFile {
  id: number;
  batch: number;
  name: string;
  /** Set when the file was not sent at all, for example `folder`. */
  refused: string | null;
}
export interface PhoneTransferEvent {
  id: number;
  deviceId: string;
  outgoing: boolean;
  batch: number;
  index: number;
  count: number;
  name: string | null;
  size: number | null;
  state: "waiting" | "running" | "saved" | "failed" | "cancelled";
  done: number;
  why: "notAllowed" | "gone" | "noSpace" | "failed" | null;
}
/** What a phone sent to this PC: one notice per batch, or per text. */
export interface PhoneReceived {
  deviceId: string;
  phoneName: string;
  kind: "files" | "text";
  saved: number;
  total: number;
  folder: string | null;
  first: string | null;
  fallback: string | null;
}
export const phoneLinkCanSendFiles = (serial: string) =>
  invoke<boolean>("phone_link_can_send_files", { serial });
export const phoneLinkSendFiles = (serial: string, paths: string[]) =>
  invoke<OutgoingFile[]>("phone_link_send_files", { serial, paths });
export const phoneLinkCancelTransfer = (id: number) =>
  invoke<boolean>("phone_link_cancel_transfer", { id });
export const onPhoneLinkTransfer = (cb: (e: PhoneTransferEvent) => void) =>
  listen<PhoneTransferEvent>("phone-link-transfer", (e) => cb(e.payload));
export const onPhoneLinkReceived = (cb: (e: PhoneReceived) => void) =>
  listen<PhoneReceived>("phone-link-received", (e) => cb(e.payload));

// SPEC-43: the phone's screen over the Companion.

/** What Rust sends on the screen's channel: a state, or a packet (small ones as numbers). */
export type ScreenMessage =
  | { state: "asking" | "live" | "lost" | "ended"; why: string | null }
  | ArrayBuffer
  | number[];

export const screenOpen = (deviceId: string, sound = true) =>
  invoke<void>("screen_open", { deviceId, sound });

export function screenStart(
  deviceId: string,
  onMessage: (message: ScreenMessage) => void,
  sound = true,
  want?: MirrorWantWire,
) {
  const channel = new Channel<ScreenMessage>();
  channel.onmessage = onMessage;
  return invoke<void>("screen_start", { deviceId, channel, sound, want });
}

export const screenTaken = (deviceId: string, pts: number) =>
  invoke<void>("screen_taken", { deviceId, pts });

/** One input for a screen the phone lets this PC control. Never logged. */
export const screenInput = (deviceId: string, input: ScreenInput) =>
  invoke<void>("screen_input", { deviceId, input });

export const screenStop = (deviceId: string) => invoke<void>("screen_stop", { deviceId });

/** Phones with an open helper Mirror or Flex window (their Companion device ids). */
export interface ActiveHelperWindows {
  mirror: string[];
  flex: string[];
}

export const screenActiveWindows = () =>
  invoke<ActiveHelperWindows>("screen_active_windows");

export const onHelperWindowsChanged = (cb: (windows: ActiveHelperWindows) => void) =>
  listen<ActiveHelperWindows>("helper-windows-changed", (e) => cb(e.payload));

/** Closes a helper Mirror or Flex window from the main window. */
export const screenCloseWindow = (deviceId: string, flex: boolean) =>
  invoke<void>("screen_close_window", { deviceId, flex });

// SPEC-45: Flex through the phone helper, for a phone `adb` does not reach. Its window uses
// `screenTaken`, `screenInput` and `screenStop`, which mean that window's session.
export const flexLinkOpen = (deviceId: string) => invoke<void>("flex_link_open", { deviceId });

export function flexLinkStart(deviceId: string, want: FlexWant, onMessage: (message: ScreenMessage) => void) {
  const channel = new Channel<ScreenMessage>();
  channel.onmessage = onMessage;
  return invoke<void>("flex_link_start", { deviceId, want, channel });
}

export const flexLinkHome = (deviceId: string) => invoke<void>("flex_link_home", { deviceId });

export const flexLinkFollow = (deviceId: string, picture: [number, number], area: [number, number]) =>
  invoke<FlexFollow>("flex_link_follow", { deviceId, picture, area });

export const flexLinkTurned = (deviceId: string, picture: [number, number]) =>
  invoke<void>("flex_link_turned", { deviceId, picture });

// SPEC-48: PC sound on the phone over the Companion.
export const pcSoundStart = (
  deviceId: string,
  alsoPlayOnPc: boolean,
  mode?: "virtual" | "all_pc",
) =>
  invoke<void>("pc_sound_start", {
    deviceId,
    alsoPlayOnPc,
    mode: mode ?? null,
  });

export const pcSoundStop = (deviceId: string) => invoke<void>("pc_sound_stop", { deviceId });

export const pcSoundSetAlsoPlayOnPc = (deviceId: string, alsoPlay: boolean) =>
  invoke<void>("pc_sound_set_also_play_on_pc", { deviceId, alsoPlay });

export const pcSoundState = (deviceId: string) =>
  invoke<PcSoundState>("pc_sound_state", { deviceId });

// SPEC-50: the phone's sound on the PC over the Companion.
export interface PhoneSoundState {
  deviceId: string;
  state: "idle" | "asking" | "live" | "lost" | "ended";
  why: string | null;
}

export const phoneSoundStart = (deviceId: string) =>
  invoke<void>("phone_sound_start", { deviceId });

export const phoneSoundStop = (deviceId: string) =>
  invoke<void>("phone_sound_stop", { deviceId });

export const phoneSoundState = (deviceId: string) =>
  invoke<PhoneSoundState>("phone_sound_state", { deviceId });

export const onPhoneSoundState = (cb: (state: PhoneSoundState) => void) =>
  listen<PhoneSoundState>("phone-sound-state", (e) => cb(e.payload));

// SPEC-51: the phone's microphone on the PC over the Companion.
export interface PhoneMicState {
  deviceId: string;
  state: "idle" | "asking" | "live" | "lost" | "ended";
  why: string | null;
  /** The Windows render output id, or `null` for the default output. */
  output: string | null;
}

/** One Windows render output the phone's microphone can play into (SPEC-51). */
export interface RenderOutput {
  id: string;
  name: string;
  isDefault: boolean;
}

export const phoneMicStart = (deviceId: string, output: string | null) =>
  invoke<void>("phone_mic_start", { deviceId, output });

export const phoneMicStop = (deviceId: string) =>
  invoke<void>("phone_mic_stop", { deviceId });

export const phoneMicState = (deviceId: string) =>
  invoke<PhoneMicState>("phone_mic_state", { deviceId });

export const phoneMicOutputs = () => invoke<RenderOutput[]>("phone_mic_outputs");

export const onPhoneMicState = (cb: (state: PhoneMicState) => void) =>
  listen<PhoneMicState>("phone-mic-state", (e) => cb(e.payload));

/** Live playback level (`0..=100`) for the phone microphone or Audio only card. */
export interface PhoneAudioLevel {
  deviceId: string;
  kind: "mic" | "sound";
  level: number;
}

export const onPhoneAudioLevel = (cb: (level: PhoneAudioLevel) => void) =>
  listen<PhoneAudioLevel>("phone-audio-level", (e) => cb(e.payload));

export const onPcSoundState = (cb: (s: PcSoundState) => void) =>
  listen<PcSoundState>("pc-sound-state", (e) => cb(e.payload));
