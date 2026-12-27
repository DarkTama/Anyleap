/** Audio only, the same for the Phone tab and the Devices page. */
import { useEffect, useState } from "react";
import { onPhoneAudioState, phoneAudioStart, phoneAudioStop } from "@/services/phoneHubService";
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
