/** Flex through the phone helper (SPEC-45 §8), for a phone `adb` does not reach: the frame of
 * the Flex window with the picture, the buttons that work this way, the taskbar and the Phone
 * load panel (SPEC-47), full screen and the resize of the display with the window. */
import { useCallback, useEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow, LogicalSize } from "@tauri-apps/api/window";
import { Minus, Square, X } from "lucide-react";
import { FlexLoadMeterButton, FlexLoadPanel } from "@/components/FlexLoadPanel";
import { FlexTaskbar, FLEX_TASKBAR_HEIGHT } from "@/components/FlexTaskbar";
import { useFlexTaskbar } from "@/components/useFlexTaskbar";
import { BAR_KEYS, ScreenBar } from "@/components/screen/ScreenBar";
import { ScreenNoticeView, useScreenNotice } from "@/components/screen/ScreenNotice";
import { useModeDefaults } from "@/components/screen/useModeDefaults";
import { useScreenActions } from "@/components/screen/useScreenActions";
import { useScreenDrop } from "@/components/screen/useScreenDrop";
import { useScreenInput, type Shortcut } from "@/components/screen/useScreenInput";
import type { ControlItemId } from "@/lib/controlBarModel";
import { fitArea, fixedSize, flexSize, flexWant } from "@/lib/flexLink";
import { KEYCODE } from "@/lib/keycodes";
import { DEFAULT_MODE_DEFAULTS, resolveLaunchSettings } from "@/lib/modeSettings";
import { loadModeDefaults } from "@/lib/persist";
import { ScreenDecoder } from "@/lib/screenDecoder";
import {
  flexLinkFollow,
  flexLinkHome,
  flexLinkStart,
  flexLinkTurned,
  screenInput,
  screenStop,
  screenTaken,
  type ScreenMessage,
} from "@/lib/tauri";
import type { CoreSettings } from "@/lib/types";
import { useAppStore } from "@/store/useAppStore";

/** The buttons of the control bar that work in a Flex this way. Screenshot, recording and
 * scroll are made on this PC; the phone's own buttons do not reach a Flex display. */
const ONLY: ControlItemId[] = [
  "back",
  "home",
  "volUp",
  "volDown",
  "dnd",
  "orientToggle",
  "screenOff",
  "screenshot",
  "record",
  "scroll",
];
/** The window rests this long before the display is resized. */
const RESIZE_MS = 150;
const FOLLOW_MS = 3000;
/** `RESTART_COOLDOWN_MS` of `flex_orientation.rs`, whose tracker a new session does not keep. */
const RESTART_MS = 30_000;
const NOTE_MS = 5000;

type State = "asking" | "live" | "lost" | "ended";
type Size = [number, number];

const screenSize = (): Size => [window.screen.availWidth || 1920, window.screen.availHeight || 1080];

const BAR_BUTTON =
  "btn-tactile inline-flex h-7 w-9 cursor-pointer items-center justify-center rounded text-text-muted hover:bg-ink-800 hover:text-text-strong";
const TEXT_BUTTON =
  "btn-tactile h-7 cursor-pointer rounded-lg border border-ink-700 bg-ink-800 px-3 text-xs font-medium text-text-strong hover:border-text-muted";

export function FlexLinkWindow({ deviceId, name }: { deviceId: string; name: string }) {
  const canShow = typeof window.VideoDecoder === "function";
  const [state, setState] = useState<State>("asking");
  const [why, setWhy] = useState<string | null>(null);
  const [shown, setShown] = useState(false);
  /** The phone takes input on the stream shown. */
  const [control, setControl] = useState(false);
  /** The phone's own screen is dark, the Flex display still runs. */
  const [screenOff, setScreenOff] = useState(false);
  const [fullscreen, setFullscreen] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  /** **Show taskbar**, as read when the Flex was started: the display is made for it. */
  const [taskbarOn, setTaskbarOn] = useState(true);
  const root = useRef<HTMLDivElement>(null);
  const minimized = useRef(false);
  const canvas = useRef<HTMLCanvasElement>(null);
  /** The picture's place, without the bars around it: its size is the display's. */
  const area = useRef<HTMLDivElement>(null);
  const decoder = useRef<ScreenDecoder | null>(null);
  /** Counts the sessions, so that one that was replaced or stopped is not heard. */
  const session = useRef(0);
  const settings = useRef<CoreSettings | null>(null);
  /** The size last asked of the phone. */
  const asked = useRef<Size | null>(null);
  const picture = useRef<Size | null>(null);
  const first = useRef(true);
  const takes = useRef(false);
  takes.current = control;
  const restarted = useRef(0);
  const lift = useRef(() => {});
  const pressed = useRef<(what: Shortcut | ControlItemId) => void>(() => {});

  const home = useCallback(() => {
    flexLinkHome(deviceId).catch((e) => setNote(String(e)));
  }, [deviceId]);
  const notice = useScreenNotice();
  const scroll = useAppStore((s) => s.modeDefaults.flex.scroll);
  useModeDefaults();
  useScreenDrop(deviceId, notice.notify);
  const input = useScreenInput({
    deviceId,
    canvas,
    active: control,
    onShortcut: (what) => pressed.current(what),
    home,
    scroll,
  });
  lift.current = input.lift;
  const actions = useScreenActions({ deviceId, canvas, notify: notice.notify });
  const { cancelRecording } = actions;
  useEffect(() => {
    if (!control) cancelRecording();
  }, [control, cancelRecording]);

  // The taskbar works while the Flex takes input; the window's label is its session.
  const sessionId = control ? `flexlink-${deviceId}` : undefined;
  const sessionNow = useRef(sessionId);
  sessionNow.current = sessionId;
  const field = input.field.ref;
  // After a click on the taskbar the keys are the phone's again.
  const focusPicture = useCallback(
    (fromMouse: boolean) => {
      if (fromMouse) field.current?.focus({ preventScroll: true });
    },
    [field],
  );
  const taskbar = useFlexTaskbar({
    sessionId,
    currentId: () => sessionNow.current,
    serial: `companion-${deviceId}`,
    isFlex: true,
    shown: taskbarOn,
    label: `flexlink-${deviceId}`,
    rootRef: root,
    minimizedRef: minimized,
    focusPicture,
  });
  // Said over the picture: a strip of its own would resize the display.
  const { error: taskbarError, dismissError } = taskbar;
  useEffect(() => {
    if (!taskbarError) return;
    setNote(taskbarError);
    dismissError();
  }, [taskbarError, dismissError]);

  // A minimized window reads nothing on the phone.
  useEffect(() => {
    const timer = setInterval(async () => {
      minimized.current = await getCurrentWindow().isMinimized();
    }, 1000);
    return () => clearInterval(timer);
  }, []);

  /** The display the picture's place asks for, or null while it has no place. */
  const wanted = useCallback((): Size | null => {
    const box = area.current?.getBoundingClientRect();
    if (!box || !settings.current) return null;
    return flexSize(box.width, box.height, window.devicePixelRatio || 1, settings.current.maxSize);
  }, []);

  const resize = useCallback(async () => {
    // A minimized window keeps the display it had.
    if (await getCurrentWindow().isMinimized()) return;
    const size = wanted();
    const live = takes.current;
    if (!size || (live && asked.current?.[0] === size[0] && asked.current[1] === size[1])) return;
    // While no stream takes input, this PC keeps the size for its next try, and it is
    // said again once one does.
    asked.current = live ? size : null;
    void screenInput(deviceId, { kind: "resize", width: size[0], height: size[1] }).catch(() => {});
  }, [deviceId, wanted]);
  const resizeNow = useRef(resize);
  resizeNow.current = resize;

  /** Gives the window the size at which the picture's place is `width` by `height`. */
  const shape = useCallback(async (width: number, height: number) => {
    const win = getCurrentWindow();
    if ((await win.isMaximized()) || (await win.isFullscreen())) return;
    const box = area.current?.getBoundingClientRect();
    if (!box) return;
    const chrome: Size = [window.innerWidth - box.width, window.innerHeight - box.height];
    const [w, h] = fitArea([width, height], screenSize(), chrome);
    await win.setSize(new LogicalSize(w, h));
  }, []);

  const toggleFullscreen = useCallback(async () => {
    const win = getCurrentWindow();
    const next = !(await win.isFullscreen());
    await win.setFullscreen(next);
    setFullscreen(next);
  }, []);

  const turn = useCallback(async () => {
    const win = getCurrentWindow();
    const box = area.current?.getBoundingClientRect();
    if (!box || !picture.current || (await win.isFullscreen())) return;
    if (await win.isMaximized()) await win.toggleMaximize();
    await flexLinkTurned(deviceId, picture.current);
    await shape(box.height, box.width);
  }, [deviceId, shape]);

  pressed.current = (what) => {
    if (what === "fullscreen") void toggleFullscreen();
    else if (what === "home") home();
    else if (what === "orientToggle") void turn();
    else if (what === "back") input.tap(KEYCODE.BACK);
    else if (what === "volUp" || what === "volDown") input.tap(BAR_KEYS[what]!);
    else if (what === "screenOff") {
      input.send({ kind: "screen", on: screenOff });
      setScreenOff(!screenOff);
    }
    // Nothing else reaches a Flex display this way.
  };

  const forget = useCallback(() => {
    decoder.current?.close();
    decoder.current = null;
    picture.current = null;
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
    // What was held is on a picture that is gone.
    if (picture.current && (picture.current[0] !== width || picture.current[1] !== height)) lift.current();
    picture.current = [width, height];
    setShown(true);
  }, []);

  const start = useCallback(async () => {
    const mine = ++session.current;
    forget();
    setState("asking");
    setWhy(null);
    setShown(false);
    setControl(false);
    setScreenOff(false);
    setNote(null);
    const defaults = await loadModeDefaults()
      .then((loaded) => loaded.modeDefaults)
      .catch(() => DEFAULT_MODE_DEFAULTS);
    if (mine !== session.current) return;
    settings.current = resolveLaunchSettings("flex", defaults);
    setScreenOff(settings.current.turnScreenOff ?? false);
    // Laid out at once: the picture's place is measured below.
    flushSync(() => setTaskbarOn(defaults.flex.showTaskbar ?? true));
    if (first.current) {
      first.current = false;
      const fixed = fixedSize(settings.current.flexDisplaySize);
      const dpr = window.devicePixelRatio || 1;
      try {
        if (settings.current.fullscreen) await toggleFullscreen();
        else if (fixed) await shape(fixed[0] / dpr, fixed[1] / dpr);
      } catch (e) {
        console.warn("[flex] window", e);
      }
      if (mine !== session.current) return;
    }
    const size = wanted() ?? [1280, 720];
    asked.current = size;
    const refused = (e: unknown) => {
      if (mine !== session.current) return;
      setControl(false);
      setState("ended");
      setWhy(String(e));
    };
    flexLinkStart(deviceId, flexWant(settings.current, size), (message: ScreenMessage) => {
      if (mine !== session.current) return;
      if (message instanceof ArrayBuffer || Array.isArray(message)) {
        decoder.current ??= new ScreenDecoder({
          Decoder: window.VideoDecoder,
          draw,
          taken: (pts) => void screenTaken(deviceId, pts),
          onStats: (s) =>
            void invoke("screen_diag_note", {
              kind: "flex",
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
      if (message.state !== "live") {
        forget();
        setControl(false);
        setScreenOff(false);
      } else if (message.why === "control") {
        setControl(true);
        setScreenOff(settings.current?.turnScreenOff ?? false);
      }
      setState(message.state);
      setWhy(message.why);
    }).catch(refused);
  }, [deviceId, draw, forget, shape, toggleFullscreen, wanted]);

  useEffect(() => {
    if (canShow) void start();
    // The window's end ends the Flex in Rust; here only the decoder is let go.
    return () => {
      session.current++;
      forget();
    };
  }, [canShow, start, forget]);

  // Asked again by this PC's main window, for a Flex that had ended.
  useEffect(() => {
    const unlisten = getCurrentWindow()
      .listen("flex-ask-again", () => void start())
      .catch(() => undefined);
    return () => void unlisten.then((un) => un?.());
  }, [start]);

  useEffect(() => {
    const el = area.current;
    if (!el || typeof ResizeObserver !== "function") return;
    let timer: ReturnType<typeof setTimeout>;
    const observer = new ResizeObserver(() => {
      clearTimeout(timer);
      timer = setTimeout(() => void resizeNow.current(), RESIZE_MS);
    });
    observer.observe(el);
    return () => {
      clearTimeout(timer);
      observer.disconnect();
    };
  }, []);

  // The window may have changed while the phone started the display.
  useEffect(() => {
    if (control) void resize();
  }, [control, resize]);

  // A turn of an app on the display, and a display that did not take its size.
  useEffect(() => {
    if (!control) return;
    const timer = setInterval(async () => {
      const win = getCurrentWindow();
      const size = wanted();
      const seen = picture.current;
      const box = area.current?.getBoundingClientRect();
      if (!size || !seen || !box || (await win.isMinimized())) return;
      const what = await flexLinkFollow(deviceId, seen, size);
      if (what.action === "resize") {
        asked.current = null;
        await resizeNow.current();
      } else if (what.action === "restart") {
        if (Date.now() - restarted.current < RESTART_MS) return;
        restarted.current = Date.now();
        await start();
      } else if (what.action === "swap") {
        // The answer is in the display's pixels.
        const scale = box.width / size[0];
        await shape(what.width * scale, what.height * scale);
      }
    }, FOLLOW_MS);
    return () => clearInterval(timer);
  }, [control, deviceId, wanted, shape, start]);

  useEffect(() => {
    if (!note) return;
    const timer = setTimeout(() => setNote(null), NOTE_MS);
    return () => clearTimeout(timer);
  }, [note]);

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
      ? `Waiting for ${name}…`
      : state === "lost"
        ? "The connection was lost. Trying again…"
        : state === "ended"
          ? why
          : !shown
            ? "Waiting for the first picture…"
            : null;
  // Only a Flex that takes input has the window to itself, as Right Ctrl + F needs that:
  // at every other state the bar is back, and its Maximize leaves full screen.
  const bare = fullscreen && control;
  // The taskbar and its panel stay in full screen, as in the window over `adb`.
  const panel = taskbarOn && taskbar.panelOpen;
  // A narrow window has the load panel under the picture, as over `adb`.
  const below = panel && taskbar.narrow;
  const maximize = () =>
    (fullscreen ? toggleFullscreen() : getCurrentWindow().toggleMaximize()).catch(console.error);

  return (
    <div
      ref={root}
      className="flex h-screen w-screen flex-col overflow-hidden bg-ink-950 text-text select-none"
    >
      {!bare && (
        <div
          onPointerDown={(e) => {
            if (e.button === 0) getCurrentWindow().startDragging().catch(() => {});
          }}
          onDoubleClick={() => void maximize()}
          className="flex h-9 shrink-0 cursor-grab items-center justify-between border-b border-ink-700 bg-ink-900 px-3 active:cursor-grabbing"
        >
          <span className="pointer-events-none min-w-0 truncate text-xs font-medium text-text-strong">
            AnyLeap Flex — {name}
          </span>
          <div
            className="flex items-center gap-0.5"
            onPointerDown={(e) => e.stopPropagation()}
            onDoubleClick={(e) => e.stopPropagation()}
          >
            {canShow && state !== "ended" && (
              <button type="button" className={TEXT_BUTTON} onClick={stop}>
                Stop
              </button>
            )}
            {canShow && state === "ended" && (
              <button type="button" className={TEXT_BUTTON} onClick={() => void start()}>
                Ask again
              </button>
            )}
            <button
              type="button"
              className={BAR_BUTTON}
              aria-label="Minimize"
              onClick={() => getCurrentWindow().minimize().catch(console.error)}
            >
              <Minus className="h-3 w-3" />
            </button>
            <button
              type="button"
              className={BAR_BUTTON}
              aria-label="Maximize"
              onClick={() => void maximize()}
            >
              <Square className="h-3 w-3" />
            </button>
            <button
              type="button"
              className={`${BAR_BUTTON} hover:bg-status-danger-solid`}
              aria-label="Close"
              // The window's end ends the Flex.
              onClick={() => getCurrentWindow().close().catch(console.error)}
            >
              <X className="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      )}

      <div className="flex min-h-0 flex-1 flex-wrap overflow-hidden">
        <div
          ref={area}
          className={`relative min-w-0 flex-1 ${below ? "h-[45%] basis-[calc(100%-52px)]" : "h-full"}`}
        >
          <canvas
            ref={canvas}
            aria-label={`Flex on ${name}`}
            className={`absolute inset-0 h-full w-full object-contain ${shown ? "" : "invisible"}`}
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
          {note && (
            <p
              role="alert"
              className="absolute inset-x-4 top-3 rounded-lg border border-ink-700 bg-ink-900 px-3 py-2 text-center text-xs text-status-warning"
            >
              {note}
            </p>
          )}
        </div>
        {panel && (
          <FlexLoadPanel
            sample={taskbar.sample}
            tasks={taskbar.tasks}
            labels={taskbar.labels}
            icons={taskbar.icons}
            narrow={taskbar.narrow}
            onClosePanel={taskbar.closePanel}
            onCloseApp={(task) => void taskbar.close(task)}
          />
        )}
        {!bare && (
          // Kept while there are no buttons, so that the display's size does not change with them.
          <div
            className={`w-[52px] shrink-0 overflow-y-auto border-l border-ink-700 bg-ink-900 ${below ? "h-[45%]" : "h-full"}`}
          >
            {control && (
              <ScreenBar
                vertical
                only={ONLY}
                deviceId={deviceId}
                screenOff={screenOff}
                onPress={(id) => pressed.current(id)}
                recording={actions.recording}
                onScreenshot={() => void actions.captureScreenshot()}
                onRecord={() => void actions.toggleRecording()}
                displayMode="flex"
              />
            )}
          </div>
        )}
      </div>
      {taskbarOn &&
        (control ? (
          <FlexTaskbar
            tasks={taskbar.tasks}
            labels={taskbar.labels}
            icons={taskbar.icons}
            narrow={taskbar.narrow}
            onHome={(fromMouse) => void taskbar.home(fromMouse)}
            onAllApps={(fromMouse) => void taskbar.allApps(fromMouse)}
            onSwitch={(task, fromMouse) => void taskbar.switchTo(task, fromMouse)}
            onClose={(task) => void taskbar.close(task)}
            rightSlot={
              <FlexLoadMeterButton
                sample={taskbar.sample}
                open={taskbar.panelOpen}
                narrow={taskbar.narrow}
                onToggle={() => void taskbar.togglePanel()}
              />
            }
          />
        ) : (
          // Its place is kept, so that the display's size does not change with it.
          <div
            className="shrink-0 border-t border-ink-700 bg-ink-900"
            style={{ height: FLEX_TASKBAR_HEIGHT }}
          />
        ))}
      <ScreenNoticeView notice={notice.notice} onDismiss={notice.dismiss} />
    </div>
  );
}
