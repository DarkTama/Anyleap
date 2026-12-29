/** Screenshot and recording of a helper-backed screen window, written on this PC. */
import { useCallback, useEffect, useRef, useState, type RefObject } from "react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { canvasPng, startCanvasRecording, type CanvasRecording } from "@/lib/screenCapture";
import { saveFrameRecording, saveFrameScreenshot } from "@/lib/tauri";
import type { ScreenNoticeOptions } from "./ScreenNotice";

/** A filename label with only characters every platform and header accepts. */
export function screenLabel(deviceId: string): string {
  const label = deviceId
    .replace(/[^a-zA-Z0-9_-]/g, "_")
    .replace(/^_+|_+$/g, "");
  return label || "device";
}

export function useScreenActions({
  deviceId,
  canvas,
  notify,
}: {
  deviceId: string;
  canvas: RefObject<HTMLCanvasElement | null>;
  notify: (text: string, options?: ScreenNoticeOptions) => void;
}) {
  const [recording, setRecording] = useState(false);
  const active = useRef<CanvasRecording | null>(null);
  const busy = useRef(false);
  const label = screenLabel(deviceId);

  const saved = useCallback(
    (text: string, path: string) => {
      notify(text, {
        actionLabel: "Show in folder",
        onAction: () => {
          void revealItemInDir(path).catch((e) => notify(String(e), { tone: "error" }));
        },
      });
    },
    [notify],
  );

  const captureScreenshot = useCallback(async () => {
    const target = canvas.current;
    if (!target) return;
    try {
      const png = await canvasPng(target);
      const result = await saveFrameScreenshot(png, label);
      saved("Screenshot saved", result.savedPath);
    } catch (e) {
      notify(String(e), { tone: "error" });
    }
  }, [canvas, label, notify, saved]);

  const toggleRecording = useCallback(async () => {
    if (busy.current) return;
    const running = active.current;
    if (!running) {
      const target = canvas.current;
      if (!target) return;
      try {
        active.current = startCanvasRecording(target);
        setRecording(true);
      } catch (e) {
        notify(String(e), { tone: "error" });
      }
      return;
    }
    busy.current = true;
    active.current = null;
    try {
      const bytes = await running.stop();
      setRecording(false);
      const result = await saveFrameRecording(bytes, label);
      saved("Recording saved", result.savedPath);
    } catch (e) {
      setRecording(false);
      notify(String(e), { tone: "error" });
    } finally {
      busy.current = false;
    }
  }, [canvas, label, notify, saved]);

  const cancelRecording = useCallback(() => {
    const running = active.current;
    active.current = null;
    if (!running) return;
    running.cancel();
    setRecording(false);
  }, []);

  useEffect(
    () => () => {
      active.current?.cancel();
      active.current = null;
    },
    [],
  );

  return { recording, captureScreenshot, toggleRecording, cancelRecording };
}
