/** Live playback level history for the phone microphone and Audio only cards. */
import { useEffect, useState } from "react";
import { onPhoneAudioLevel } from "@/lib/tauri";

/** Number of ~80 ms samples kept for the mini sparkline (~1.6 s). */
export const AUDIO_LEVEL_SAMPLES = 20;

function silentSamples(): number[] {
  return Array<number>(AUDIO_LEVEL_SAMPLES).fill(0);
}

export function usePhoneAudioLevel(
  deviceId: string,
  kind: "mic" | "sound",
  active: boolean,
): number[] {
  const [levels, setLevels] = useState<number[]>(silentSamples);

  useEffect(() => {
    if (!active || !deviceId) {
      setLevels(silentSamples());
      return;
    }
    let alive = true;
    let unlisten: (() => void) | undefined;
    setLevels(silentSamples());
    void onPhoneAudioLevel((sample) => {
      if (!alive || sample.deviceId !== deviceId || sample.kind !== kind) return;
      const level = Math.max(0, Math.min(100, Math.round(sample.level)));
      setLevels((prev) => [...prev, level].slice(-AUDIO_LEVEL_SAMPLES));
    })
      .then((un) => (alive ? (unlisten = un) : un()))
      .catch(() => {});
    return () => {
      alive = false;
      unlisten?.();
    };
  }, [active, deviceId, kind]);

  return levels;
}
