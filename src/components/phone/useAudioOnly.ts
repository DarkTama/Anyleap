/** Audio only, the same for the Phone tab and the Devices page. */
import { useEffect, useState } from "react";
import { onPhoneAudioState, phoneAudioStart, phoneAudioStop } from "@/services/phoneHubService";
import {
  onPhoneSoundState,
  phoneSoundStart,
  phoneSoundState,
  phoneSoundStop,
  type PhoneSoundState,
} from "@/lib/tauri";
import { usePhoneHubStore } from "@/stores/phoneHubStore";

export function useAudioOnly(serial: string, onError: (message: string | null) => void) {
  const playing = usePhoneHubStore((s) => Boolean(s.audioPlayingBySerial[serial]));
  const apply = usePhoneHubStore((s) => s.applyAudioState);
  const [busy, setBusy] = useState(false);

  const toggle = async () => {
    setBusy(true);
    onError(null);
    try {
      await (playing ? phoneAudioStop(serial) : phoneAudioStart(serial));
      apply(serial, !playing);
    } catch (e) {
      onError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return { playing, busy, toggle };
}

/** Audio only through the phone helper for a Companion-only phone (SPEC-50). */
export function usePhoneSound(deviceId: string, onError: (message: string | null) => void) {
  const [state, setState] = useState<PhoneSoundState["state"]>("idle");
  const [why, setWhy] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const active = state === "asking" || state === "live" || state === "lost";

  useEffect(() => {
    if (!deviceId) return;
    let alive = true;
    let unlisten: (() => void) | undefined;
    void phoneSoundState(deviceId)
      .then((s) => {
        if (alive) {
          setState(s.state);
          setWhy(s.why);
        }
      })
      .catch(() => {});
    void onPhoneSoundState((s) => {
      if (alive && s.deviceId === deviceId) {
        setState(s.state);
        setWhy(s.why);
      }
    })
      .then((un) => (alive ? (unlisten = un) : un()))
      .catch(() => {});
    return () => {
      alive = false;
      unlisten?.();
    };
  }, [deviceId]);

  const toggle = async () => {
    setBusy(true);
    onError(null);
    try {
      if (active) {
        await phoneSoundStop(deviceId);
        setState("idle");
        setWhy(null);
      } else {
        await phoneSoundStart(deviceId);
      }
    } catch (e) {
      onError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return { active, state, why, busy, toggle };
}

/** Mounted once by the app: audio can end by itself, whichever tab is open. */
export function usePhoneAudioListener(): void {
  const apply = usePhoneHubStore((s) => s.applyAudioState);
  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    void onPhoneAudioState((p) => apply(p.serial, p.playing))
      .then((un) => (active ? (unlisten = un) : un()))
      .catch(() => {});
    return () => {
      active = false;
      unlisten?.();
    };
  }, [apply]);
}
