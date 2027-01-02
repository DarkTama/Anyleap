/** The phone's microphone on the PC over the Companion (SPEC-51). */
import { useEffect, useState } from "react";
import {
  onPhoneMicState,
  phoneMicOutputs,
  phoneMicStart,
  phoneMicState,
  phoneMicStop,
  type PhoneMicState,
  type RenderOutput,
} from "@/lib/tauri";

const OUTPUT_KEY = "anyleap.phoneMicOutput";

function storedOutput(): string {
  try {
    return localStorage.getItem(OUTPUT_KEY) ?? "";
  } catch {
    return "";
  }
}

function storeOutput(id: string) {
  try {
    localStorage.setItem(OUTPUT_KEY, id);
  } catch {
    // The choice still holds for this window.
  }
}

export function usePhoneMic(deviceId: string, onError: (message: string | null) => void) {
  const [state, setState] = useState<PhoneMicState["state"]>("idle");
  const [why, setWhy] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [outputs, setOutputs] = useState<RenderOutput[]>([]);
  const [selectedOutput, setSelectedOutputState] = useState(storedOutput);
  const active = state === "asking" || state === "live" || state === "lost";

  const setSelectedOutput = (id: string) => {
    setSelectedOutputState(id);
    storeOutput(id);
  };

  useEffect(() => {
    if (!deviceId) return;
    let alive = true;
    let unlisten: (() => void) | undefined;
    void phoneMicOutputs()
      .then((list) => {
        if (alive) setOutputs(list);
      })
      .catch(() => {});
    void phoneMicState(deviceId)
      .then((s) => {
        if (alive) {
          setState(s.state);
          setWhy(s.why);
        }
      })
      .catch(() => {});
    void onPhoneMicState((s) => {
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
        await phoneMicStop(deviceId);
        setState("idle");
        setWhy(null);
      } else {
        await phoneMicStart(deviceId, selectedOutput || null);
      }
    } catch (e) {
      onError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return { active, state, why, busy, outputs, selectedOutput, setSelectedOutput, toggle };
}
