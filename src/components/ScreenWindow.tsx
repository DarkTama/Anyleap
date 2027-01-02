/** The window that shows a phone's screen (SPEC-43): the picture, its state, Stop and Ask
 * again. A phone that lets this PC control it (SPEC-45) also takes mouse, touch and keys. */
import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow, LogicalSize } from "@tauri-apps/api/window";
import { BAR_KEYS, ScreenBar } from "@/components/screen/ScreenBar";
import { ScreenNoticeView, useScreenNotice } from "@/components/screen/ScreenNotice";
import { useModeDefaults } from "@/components/screen/useModeDefaults";
import { useScreenActions } from "@/components/screen/useScreenActions";
import { useScreenDrop } from "@/components/screen/useScreenDrop";
import { useScreenInput } from "@/components/screen/useScreenInput";
import type { ControlItemId } from "@/lib/controlBarModel";
import { DEFAULT_MODE_DEFAULTS, resolveLaunchSettings } from "@/lib/modeSettings";
import { mirrorWant } from "@/lib/mirrorWant";
import { loadModeDefaults } from "@/lib/persist";
import { ScreenDecoder } from "@/lib/screenDecoder";
import { screenStart, screenStop, screenTaken, type ScreenMessage } from "@/lib/tauri";
import type { CoreSettings } from "@/lib/types";
import { useAppStore } from "@/store/useAppStore";

const BAR_HEIGHT = 48;
/** With the row of the phone's buttons. */
const CONTROL_BAR_HEIGHT = 88;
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

async function takeShape(width: number, height: number, bar: number) {
  const win = getCurrentWindow();
  if (await win.isMaximized()) return;
  const [w, h] = fitWindow(
    width,
    height,
    window.screen.availWidth || 1920,
    window.screen.availHeight || 1080,
    bar,
  );
  await win.setSize(new LogicalSize(w, h));
}

const BUTTON =
  "btn-tactile min-h-8 rounded-lg border border-ink-700 bg-ink-800 px-3 text-xs font-medium text-text-strong hover:border-text-muted cursor-pointer";

export function ScreenWindow({
  deviceId,
  name,
  sound = true,
}: {
  deviceId: string;
  name: string;
  /** Sound follows the Mirror mode's stored setting (SPEC-50). */
  sound?: boolean;
}) {
  const canShow = typeof window.VideoDecoder === "function";
  const [state, setState] = useState<State>("asking");
  const [why, setWhy] = useState<string | null>(null);
  const [shown, setShown] = useState(false);
  const [quiet, setQuiet] = useState(false);
  /** The phone takes input on the stream shown. */
  const [control, setControl] = useState(false);
  const [screenOff, setScreenOff] = useState(false);
  const canvas = useRef<HTMLCanvasElement>(null);
  const decoder = useRef<ScreenDecoder | null>(null);
  const size = useRef("");
  const quietTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  /** Counts the sessions, so that one that was replaced or stopped is not heard. */
  const session = useRef(0);
  const bar = useRef(BAR_HEIGHT);
  const pressed = useRef<(id: ControlItemId) => void>(() => {});
  /** The launch settings of the current session, as read from the Mirror mode's saved ones. */
  const settings = useRef<CoreSettings | null>(null);
  const first = useRef(true);
  const notice = useScreenNotice();
  const scroll = useAppStore((s) => s.modeDefaults.mirror.scroll);
  useModeDefaults();
  useScreenDrop(deviceId, notice.notify);
  const input = useScreenInput({
    deviceId,
    canvas,
    active: control,
    // Full screen is a Flex window's.
    onShortcut: (id) => void (id !== "fullscreen" && pressed.current(id)),
    scroll,
  });
  const { forget: letGo } = input;
  const actions = useScreenActions({ deviceId, canvas, notify: notice.notify });
  const { cancelRecording } = actions;
  useEffect(() => {
    if (!control) cancelRecording();
  }, [control, cancelRecording]);

  pressed.current = (id) => {
    const code = BAR_KEYS[id];
    if (code !== undefined) input.tap(code);
    else if (id === "notifications") input.send({ kind: "panel", what: "notifications" });
    else if (id === "orientToggle") input.send({ kind: "panel", what: "rotate" });
    else if (id === "screenOff") {
      input.send({ kind: "screen", on: screenOff });
      setScreenOff(!screenOff);
    }
  };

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
      // The phone lets go of what is held when it turns.
      letGo();
      takeShape(width, height, bar.current).catch((e) => console.warn("[screen] resize", e));
    }
    setShown(true);
    listen();
  }, [listen, letGo]);

  const start = useCallback(async () => {
    const mine = ++session.current;
    forget();
    setState("asking");
    setWhy(null);
    setShown(false);
    setControl(false);
    setScreenOff(false);
    const defaults = await loadModeDefaults()
      .then((loaded) => loaded.modeDefaults)
      .catch(() => DEFAULT_MODE_DEFAULTS);
    if (mine !== session.current) return;
    const launch = resolveLaunchSettings("mirror", defaults);
    settings.current = launch;
    setScreenOff(launch.turnScreenOff ?? false);
    if (first.current) {
      first.current = false;
      if (launch.fullscreen) {
        try {
          await getCurrentWindow().setFullscreen(true);
        } catch (e) {
          console.warn("[screen] fullscreen", e);
        }
      }
      if (mine !== session.current) return;
    }
    screenStart(
      deviceId,
      (message: ScreenMessage) => {
      if (mine !== session.current) return;
      if (message instanceof ArrayBuffer || Array.isArray(message)) {
        decoder.current ??= new ScreenDecoder({
          Decoder: window.VideoDecoder,
          draw,
          taken: (pts) => void screenTaken(deviceId, pts),
          onStats: (s) =>
            void invoke("screen_diag_note", {
              kind: "mirror",
              decoded: s.decoded,
              dropped: s.dropped,
              maxQueue: s.maxQueue,
              avgDecodeMs: s.avgDecodeMs,
              maxDecodeMs: s.maxDecodeMs,
              avgDrawMs: s.avgDrawMs,
              maxDrawMs: s.maxDrawMs,
            }).catch(() => {}),
        });
        decoder.current.push(Array.isArray(message) ? new Uint8Array(message).buffer : message);
        return;
      }
      // A new stream brings its own configuration and starts its own clock.
      if (message.state === "live") listen();
      else forget();
      const controls = message.state === "live" && message.why === "control";
      if (message.state !== "live" || controls) {
        setControl(controls);
        bar.current = controls ? CONTROL_BAR_HEIGHT : BAR_HEIGHT;
      }
      // The phone's display is on again at every end; a shown stream follows the setting.
      if (message.state !== "live") setScreenOff(false);
      else setScreenOff(settings.current?.turnScreenOff ?? false);
      setState(message.state);
      setWhy(message.why);
      },
      sound,
      mirrorWant(launch),
    ).catch((e) => {
      if (mine !== session.current) return;
      setControl(false);
      setState("ended");
      setWhy(String(e));
    });
  }, [deviceId, draw, forget, listen, sound]);

  useEffect(() => {
    if (canShow) void start();
    // The window's end ends the session in Rust; here only the decoder is let go.
    return () => {
      session.current++;
      forget();
    };
  }, [canShow, start, forget]);

  const stop = () => {
    session.current++;
    forget();
    setControl(false);
    setState("ended");
    setWhy("Stopped.");
    void screenStop(deviceId);
  };

  const message = !canShow
    ? "This PC cannot show the video."
    : state === "asking"
      ? why === "control"
        ? `Waiting for ${name}…`
        : why === "helper"
          ? `Waiting for ${name}. Tap the notification on the phone.`
          : `Waiting for ${name}. Tap the notification on the phone, then agree to Android's question.`
      : state === "lost"
        ? "The connection was lost. Trying again…"
        : state === "ended"
          ? why
          : quiet && !control // the helper sends nothing while the screen stands still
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
        {control && (
          <div
            aria-label={`Control ${name}`}
            className="absolute inset-0 touch-none"
            onContextMenu={(e) => e.preventDefault()}
            {...input.surface}
          >
            <textarea
              {...input.field}
              aria-label="Type on the phone"
              className="absolute h-px w-px resize-none opacity-0"
              autoComplete="off"
              autoCorrect="off"
              spellCheck={false}
            />
          </div>
        )}
      </div>
      {control && (
        <div className="shrink-0 border-t border-ink-700 bg-ink-900 py-1">
          <ScreenBar
            deviceId={deviceId}
            screenOff={screenOff}
            onPress={(id) => pressed.current(id)}
            recording={actions.recording}
            onScreenshot={() => void actions.captureScreenshot()}
            onRecord={() => void actions.toggleRecording()}
            displayMode="mirror"
          />
        </div>
      )}
      <div
        className="flex shrink-0 items-center gap-2 border-t border-ink-700 bg-ink-900 px-3"
        style={{ height: BAR_HEIGHT }}
      >
        <p className="min-w-0 flex-1 truncate text-xs text-text-muted">
          {control ? name : `${name} · View only`}
        </p>
        {canShow && state !== "ended" && (
          <button type="button" className={BUTTON} onClick={stop}>
            Stop
          </button>
        )}
        {canShow && state === "ended" && (
          <button type="button" className={BUTTON} onClick={() => void start()}>
            Ask again
          </button>
        )}
      </div>
      <ScreenNoticeView notice={notice.notice} onDismiss={notice.dismiss} />
    </div>
  );
}
