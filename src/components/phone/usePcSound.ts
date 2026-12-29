/** PC sound on the phone over the Companion link (SPEC-48). */
import { useEffect, useState } from "react";
import {
  onPcSoundState,
  pcSoundSetAlsoPlayOnPc,
  pcSoundStart,
  pcSoundState,
  pcSoundStop,
} from "@/lib/tauri";
import type { PcSoundState } from "@/lib/types";

export function usePcSound(
  deviceId: string | undefined,
  onError: (message: string | null) => void,
) {
  const [status, setStatus] = useState<PcSoundState | null>(null);
  const [alsoPlayOnPc, setAlsoLocal] = useState(false);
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

  const toggle = async () => {
    if (!deviceId) return;
    setBusy(true);
    onError(null);
    try {
      if (active) {
        await pcSoundStop(deviceId);
      } else {
        await pcSoundStart(deviceId, alsoPlayOnPc);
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
    busy,
    toggle,
  };
}
