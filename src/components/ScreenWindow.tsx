/** The window that shows a phone's screen (SPEC-43): the picture, its state, Stop and Ask
 * again. Nothing can be touched or typed. */
import { useCallback, useEffect, useRef, useState } from "react";
import { getCurrentWindow, LogicalSize } from "@tauri-apps/api/window";
import { ScreenDecoder } from "@/lib/screenDecoder";
import { screenStart, screenStop, screenTaken, type ScreenMessage } from "@/lib/tauri";

const BAR_HEIGHT = 48;
/** How long without a picture before the window says so. */
const QUIET_MS = 3000;

type State = "asking" | "live" | "lost" | "ended";

/** The window's inner size for a picture: its shape, inside nine tenths of the screen, never
 * larger than the picture, with the bar below. */
export function fitWindow(
  width: number,
  height: number,
  screenWidth: number,
  screenHeight: number,
  bar: number,
): [number, number] {
  const scale = Math.min((screenWidth * 0.9) / width, (screenHeight * 0.9 - bar) / height, 1);
  return [Math.round(width * scale), Math.round(height * scale) + bar];
}

async function takeShape(width: number, height: number) {
  const win = getCurrentWindow();
  if (await win.isMaximized()) return;
  const [w, h] = fitWindow(
    width,
    height,
    window.screen.availWidth || 1920,
    window.screen.availHeight || 1080,
    BAR_HEIGHT,
  );
  await win.setSize(new LogicalSize(w, h));
}

const BUTTON =
  "btn-tactile min-h-8 rounded-lg border border-ink-700 bg-ink-800 px-3 text-xs font-medium text-text-strong hover:border-text-muted cursor-pointer";

export function ScreenWindow({ deviceId, name }: { deviceId: string; name: string }) {
  const canShow = typeof window.VideoDecoder === "function";
  const [state, setState] = useState<State>("asking");
  const [why, setWhy] = useState<string | null>(null);
  const [shown, setShown] = useState(false);
  const [quiet, setQuiet] = useState(false);
  const canvas = useRef<HTMLCanvasElement>(null);
  const decoder = useRef<ScreenDecoder | null>(null);
  const size = useRef("");
  const quietTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  /** Counts the sessions, so that one that was replaced or stopped is not heard. */
  const session = useRef(0);

  const forget = useCallback(() => {
    clearTimeout(quietTimer.current);
    decoder.current?.close();
    decoder.current = null;
    setQuiet(false);
  }, []);

  /** Says so when no picture comes for a while, from now on. */
  const listen = useCallback(() => {
    setQuiet(false);
    clearTimeout(quietTimer.current);
    quietTimer.current = setTimeout(() => setQuiet(true), QUIET_MS);
  }, []);

  const draw = useCallback((frame: VideoFrame) => {
    const { displayWidth: width, displayHeight: height } = frame;
    const target = canvas.current;
    if (target) {
      if (target.width !== width || target.height !== height) {
        target.width = width;
        target.height = height;
      }
      target.getContext("2d")?.drawImage(frame, 0, 0);
    }
    if (size.current !== `${width}x${height}`) {
      size.current = `${width}x${height}`;
      takeShape(width, height).catch((e) => console.warn("[screen] resize", e));
    }
    setShown(true);
    listen();
  }, [listen]);

  const start = useCallback(() => {
    const mine = ++session.current;
    forget();
    setState("asking");
    setWhy(null);
    setShown(false);
    screenStart(deviceId, (message: ScreenMessage) => {
      if (mine !== session.current) return;
      if (message instanceof ArrayBuffer || Array.isArray(message)) {
        decoder.current ??= new ScreenDecoder({
          Decoder: window.VideoDecoder,
          draw,
          taken: (pts) => void screenTaken(deviceId, pts),
        });
        decoder.current.push(Array.isArray(message) ? new Uint8Array(message).buffer : message);
        return;
      }
      // A new stream brings its own configuration and starts its own clock.
      if (message.state === "live") listen();
      else forget();
      setState(message.state);
      setWhy(message.why);
    }).catch((e) => {
      if (mine !== session.current) return;
      setState("ended");
      setWhy(String(e));
    });
  }, [deviceId, draw, forget, listen]);

  useEffect(() => {
    if (canShow) start();
    // The window's end ends the session in Rust; here only the decoder is let go.
    return () => {
      session.current++;
      forget();
    };
  }, [canShow, start, forget]);

  const stop = () => {
    session.current++;
    forget();
    setState("ended");
    setWhy("Stopped.");
    void screenStop(deviceId);
  };

  const message = !canShow
    ? "This PC cannot show the video."
    : state === "asking"
      ? why === "helper"
        ? `Waiting for ${name}. Tap the notification on the phone.`
        : `Waiting for ${name}. Tap the notification on the phone, then agree to Android's question.`
      : state === "lost"
        ? "The connection was lost. Trying again…"
        : state === "ended"
          ? why
          : quiet
            ? "No new picture. The phone's screen may be off, or the app it shares is not in front."
            : !shown
              ? "Waiting for the first picture…"
              : null;

  return (
    <div className="flex h-screen flex-col bg-ink-950 text-text select-none">
      <div className="relative min-h-0 flex-1">
        <canvas
          ref={canvas}
          aria-label={`Screen of ${name}`}
          className={`h-full w-full object-contain ${shown ? "" : "invisible"}`}
        />
        <div role="status" className="absolute inset-0 flex items-center justify-center p-4">
          {message && (
            <p className="max-w-72 rounded-lg border border-ink-700 bg-ink-900 px-4 py-3 text-center text-xs leading-5 text-text-strong">
              {message}
            </p>
          )}
        </div>
      </div>
      <div
        className="flex shrink-0 items-center gap-2 border-t border-ink-700 bg-ink-900 px-3"
        style={{ height: BAR_HEIGHT }}
      >
        <p className="min-w-0 flex-1 truncate text-xs text-text-muted">
          {name} · View only
        </p>
        {canShow && state !== "ended" && (
          <button type="button" className={BUTTON} onClick={stop}>
            Stop
          </button>
        )}
        {canShow && state === "ended" && (
          <button type="button" className={BUTTON} onClick={start}>
            Ask again
          </button>
        )}
      </div>
    </div>
  );
}
