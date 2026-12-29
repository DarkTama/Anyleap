/** PC sound on the phone over the Companion link (SPEC-48) and its Windows output device mode (SPEC-49). */
import { useEffect, useState } from "react";
import {
  onPcSoundState,
  pcSoundSetAlsoPlayOnPc,
  pcSoundStart,
  pcSoundState,
  pcSoundStop,
} from "@/lib/tauri";
import type { PcSoundState } from "@/lib/types";

export type PcSoundMode = "virtual" | "all_pc";

function modeOf(value: string | undefined): PcSoundMode | null {
  return value === "virtual" || value === "all_pc" ? value : null;
}

export function usePcSound(
  deviceId: string | undefined,
  onError: (message: string | null) => void,
  defaultMode: PcSoundMode = "all_pc",
) {
  const [status, setStatus] = useState<PcSoundState | null>(null);
  const [alsoPlayOnPc, setAlsoLocal] = useState(false);
  const [chosenMode, setChosenMode] = useState<PcSoundMode | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!deviceId) {
      setStatus(null);
      return;
    }
    let active = true;
    let unlisten: (() => void) | undefined;

    void pcSoundState(deviceId)
      .then((s) => {
        if (!active) return;
        setStatus(s);
        if (s.state !== "idle") setAlsoLocal(s.alsoPlayOnPc);
      })
      .catch(() => {});

    void onPcSoundState((s) => {
      if (active && s.deviceId === deviceId) {
        setStatus(s);
        setAlsoLocal(s.alsoPlayOnPc);
      }
    })
      .then((un) => (active ? (unlisten = un) : un()))
      .catch(() => {});

    return () => {
      active = false;
      unlisten?.();
    };
  }, [deviceId]);

  const active =
    status?.state === "asking" || status?.state === "live" || status?.state === "lost";
  // While a session runs, show the mode the backend actually uses; otherwise
  // the user's choice (or the SAR-based default).
  const statusMode = active ? modeOf(status?.mode) : null;
  const mode: PcSoundMode = statusMode ?? chosenMode ?? defaultMode;
  const setMode = (next: PcSoundMode) => setChosenMode(next);

  const toggle = async () => {
    if (!deviceId) return;
    setBusy(true);
    onError(null);
    try {
      if (active) {
        await pcSoundStop(deviceId);
      } else {
        await pcSoundStart(deviceId, alsoPlayOnPc, mode);
      }
    } catch (e) {
      onError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const setAlsoPlayOnPc = (next: boolean) => {
    setAlsoLocal(next);
    if (deviceId && active) {
      void pcSoundSetAlsoPlayOnPc(deviceId, next).catch(() => {});
    }
  };

  return {
    active,
    state: status?.state ?? "idle",
    pcSpeakers: status?.pcSpeakers ?? "unmuted",
    why: status?.why ?? null,
    alsoPlayOnPc,
    setAlsoPlayOnPc,
    mode,
    setMode,
    busy,
    toggle,
  };
}
