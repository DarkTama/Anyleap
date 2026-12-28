import * as tauriEvent from "@tauri-apps/api/event";
import { useAppStore } from "@/store/useAppStore";
import {
  resolveLaunchSettings,
  toScrollConfig,
  type CameraModeSettings,
  type DisplayMode,
  type MirrorMode,
  type ModeSettings,
} from "./modeSettings";
import { saveModeDefaults, saveModeDefaultsNotice } from "./persist";
import { sessionIdFor } from "./sessionChoice";
import { restartWithAudioBuffer, setScrollFeel, showMainWindow } from "./tauri";
import type { CoreSettings } from "./types";

function safeEmit(event: string, payload: unknown): void {
  try {
    if (typeof tauriEvent.emit === "function") {
      void Promise.resolve(tauriEvent.emit(event, payload)).catch(() => {});
    }
  } catch {
    // Ignore outside Tauri webview contexts (e.g. unit tests)
  }
}

/** Edit one mode's defaults and persist. Writes only the given mode (SPEC-28 §5.1). */
export function editMode<M extends MirrorMode>(
  mode: M,
  patch: Partial<M extends "camera" ? CameraModeSettings : ModeSettings>,
): void {
  useAppStore.getState().updateMode(mode, patch);
  const state = useAppStore.getState();
  void saveModeDefaults(state.modeDefaults).catch(() => {});
  safeEmit("mode-defaults", state.modeDefaults);

  if (mode !== "camera" && "scroll" in patch && patch.scroll) {
    const scroll = (state.modeDefaults[mode] as ModeSettings).scroll;
    const cfg = toScrollConfig(scroll);
    for (const s of state.sessions) {
      if (s.mode === "camera") continue;
      const sessionMode = state.sessionModes[s.id] ?? launchMode(state.currentMode);
      if (sessionMode === mode) {
        void setScrollFeel(s.serial, cfg).catch(() => {});
        state.setDeviceToggle(s.serial, "swipeScroll", scroll.style === "paged");
      }
    }
  }

  if (mode !== "camera" && "audioBuffer" in patch && patch.audioBuffer !== undefined) {
    const modeState = state.modeDefaults[mode] as ModeSettings;
    if (!modeState.noAudio) {
      const buf = modeState.audioBuffer ?? "auto";
      for (const s of state.sessions) {
        if (s.mode === "camera") continue;
        const sessionMode = state.sessionModes[s.id] ?? launchMode(state.currentMode);
        if (sessionMode === mode) {
          // Named by itself where the phone has several, so that each gets it.
          const named: [] | [string] = sessionIdFor(state.sessions, s.serial) ? [s.id] : [];
          void restartWithAudioBuffer?.(s.serial, buf, ...named)?.catch(() => {});
        }
      }
    }
  }
}

export interface OpenPhoneTabPayload {
  serial: string;
  tab: "overview" | "apps";
}

/** Opens the Phone tab of a phone, bringing the main window to front. */
export function openPhoneTab(serial: string, tab: OpenPhoneTabPayload["tab"]): void {
  const payload: OpenPhoneTabPayload = { serial, tab };
  safeEmit("open-phone-tab", payload);
  if (typeof window !== "undefined") {
    window.dispatchEvent(
      new CustomEvent<OpenPhoneTabPayload>("anyleap:open-phone-tab", { detail: payload }),
    );
  }
  void showMainWindow().catch(() => {});
}

export interface OpenSettingsPayload {
  section: "phone";
  mode: DisplayMode;
}

/** Open Settings -> Phone mirroring (selected mode tab), bringing the main window to front. */
export function openPhoneMirroringSettings(mode: DisplayMode): void {
  const payload: OpenSettingsPayload = { section: "phone", mode };
  safeEmit("open-settings", payload);
  if (typeof window !== "undefined") {
    window.dispatchEvent(new CustomEvent<OpenSettingsPayload>("anyleap:open-settings", { detail: payload }));
  }
  void showMainWindow().catch(() => {});
}

export function dismissModeNotice(): void {
  useAppStore.getState().setModeDefaultsNotice(false);
  void saveModeDefaultsNotice(false).catch(() => {});
}

/** Display mode to launch with: the selected mode, Camera falls back to Mirror's object. */
export function launchMode(mode: MirrorMode): DisplayMode {
  return mode === "camera" ? "mirror" : mode;
}

/** The preset Rust opens a session's window with (SPEC-38). */
export function selectedPreset(): DisplayMode {
  return launchMode(useAppStore.getState().currentMode);
}

/** Resolved launch settings for the currently selected mode (Devices, palette, Phone Hub). */
export function resolveSelectedLaunchSettings(): CoreSettings {
  const { currentMode, modeDefaults } = useAppStore.getState();
  return resolveLaunchSettings(launchMode(currentMode), modeDefaults);
}
