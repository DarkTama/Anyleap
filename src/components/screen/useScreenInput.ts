/** The pointer, wheel and keyboard of a screen window that may control the phone (SPEC-45 §8).
 * Nothing stays pressed: losing the pointer, the focus or the window lifts all, and while
 * something is held the phone hears so every `BEAT_MS`. Nothing typed is logged. */
import {
  useCallback,
  useEffect,
  useRef,
  type ClipboardEvent,
  type PointerEvent,
  type RefObject,
  type WheelEvent,
} from "react";
import { KEYCODE } from "@/lib/keycodes";
import {
  BEAT_MS,
  Fingers,
  WHEEL_BATCH_MS,
  addWheel,
  keyPress,
  mirrored,
  mouseButton,
  scrollWheel,
  textPieces,
  toPicture,
  wheelNotches,
  type ScreenInput,
  type WheelTurn,
  type WheelScrollPrefs,
} from "@/lib/screenInput";
import { screenInput } from "@/lib/tauri";

/** The DOM's bit of each mouse button in `buttons`. */
const BIT = [1, 4, 2, 8, 16];

/** What Right Ctrl and a key do. */
export type Shortcut = "back" | "home" | "recents" | "power" | "screenOff" | "notifications" | "orientToggle" | "volUp" | "volDown" | "fullscreen";
const SHORTCUTS: Record<string, Shortcut> = {
  KeyB: "back",
  KeyF: "fullscreen",
  KeyH: "home",
  KeyS: "recents",
  KeyP: "power",
  KeyO: "screenOff",
  KeyN: "notifications",
  KeyR: "orientToggle",
  ArrowUp: "volUp",
  ArrowDown: "volDown",
};

type Pressed = NonNullable<ReturnType<typeof mouseButton>>;

export function useScreenInput({
  deviceId,
  canvas,
  active,
  onShortcut,
  home,
  scroll,
}: {
  deviceId: string;
  canvas: RefObject<HTMLCanvasElement | null>;
  /** The phone takes input on the stream shown. */
  active: boolean;
  onShortcut: (what: Shortcut) => void;
  /** A Flex display's own Home, in place of the phone's Home key. */
  home?: () => void;
  /** The mode's stored scroll style and speed. */
  scroll?: WheelScrollPrefs;
}) {
  const fingers = useRef(new Fingers());
  /** The mouse's buttons that are down, by the DOM's number, with what each one did. */
  const pressed = useRef(new Map<number, Pressed>());
  /** The keys that are down, by their place. */
  const keys = useRef(new Map<string, number>());
  /** The pointer of a pinch with Ctrl. */
  const pinch = useRef<number | null>(null);
  const rightCtrl = useRef(false);
  const field = useRef<HTMLTextAreaElement>(null);
  const shortcut = useRef(onShortcut);
  shortcut.current = onShortcut;
  /** Wheel turns not yet sent, and the timer that sends them together. */
  const wheel = useRef<WheelTurn | null>(null);
  const wheelTimer = useRef<ReturnType<typeof setTimeout>>(undefined);

  const send = useCallback(
    (input: ScreenInput) => {
      // Fails only when the window goes, which ends the session by itself.
      if (active) void screenInput(deviceId, input).catch(() => {});
    },
    [deviceId, active],
  );

  const cancelWheel = useCallback(() => {
    clearTimeout(wheelTimer.current);
    wheelTimer.current = undefined;
    wheel.current = null;
  }, []);

  /** Sends the wheel turns gathered since the last one as a single input. */
  const flushWheel = useCallback(() => {
    clearTimeout(wheelTimer.current);
    wheelTimer.current = undefined;
    const turn = wheel.current;
    wheel.current = null;
    if (turn) send({ kind: "wheel", ...turn });
  }, [send]);

  const forget = useCallback(() => {
    cancelWheel();
    fingers.current.clear();
    pressed.current.clear();
    keys.current.clear();
    pinch.current = null;
    rightCtrl.current = false;
  }, [cancelWheel]);

  const lift = useCallback(() => {
    cancelWheel();
    send({ kind: "lift" });
    forget();
  }, [send, forget, cancelWheel]);

  const held = () => fingers.current.size > 0 || pressed.current.size > 0 || keys.current.size > 0;
  const buttons = () =>
    [...pressed.current.values()].reduce((all, p) => ("touch" in p ? all | p.touch : all), 0);

  const key = useCallback(
    (code: number, down: boolean, meta = 0, repeat = 0) => send({ kind: "key", down, code, repeat, meta }),
    [send],
  );
  /** A key pressed and let go. */
  const tap = useCallback(
    (code: number) => {
      key(code, true);
      key(code, false);
    },
    [key],
  );
  const type = useCallback(
    (text: string) => textPieces(text).forEach((piece) => send({ kind: "text", text: piece })),
    [send],
  );

  const at = (e: { clientX: number; clientY: number }, clamp: boolean) => {
    const c = canvas.current;
    return c && toPicture(e.clientX, e.clientY, c.getBoundingClientRect(), c.width, c.height, clamp);
  };

  const touch = (finger: number, action: "down" | "up" | "move", where: NonNullable<ReturnType<typeof at>>, pressure: number) =>
    send({ kind: "touch", finger, action, at: where, pressure });

  const press = (e: PointerEvent) => {
    const what = mouseButton(e.button, e.shiftKey);
    if (!what || pressed.current.has(e.button)) return;
    if ("touch" in what) {
      const where = at(e, false);
      if (!where) return;
      pressed.current.set(e.button, what);
      send({ kind: "mouse", action: "down", button: what.touch, buttons: buttons(), at: where });
    } else {
      pressed.current.set(e.button, what);
      if ("back" in what) send({ kind: "back", down: true });
      else if (what.key === KEYCODE.HOME && home) home();
      else key(what.key, true);
    }
  };

  const release = (e: PointerEvent) => {
    const what = pressed.current.get(e.button);
    if (!what) return;
    pressed.current.delete(e.button);
    if ("touch" in what) {
      const where = at(e, true);
      if (where) send({ kind: "mouse", action: "up", button: what.touch, buttons: buttons(), at: where });
      else lift();
    } else if ("back" in what) {
      send({ kind: "back", down: false });
    } else if (what.key !== KEYCODE.HOME || !home) {
      key(what.key, false);
    }
  };

  const pinched = (action: "down" | "up" | "move", pointer: number, e: PointerEvent) => {
    const where = at(e, action !== "down");
    if (!where) return false;
    const first = fingers.current.take(pointer);
    const second = fingers.current.take(-1 - pointer);
    if (first === null || second === null) return false;
    const pressure = action === "up" ? 0 : 1000;
    touch(first, action, where, pressure);
    touch(second, action, mirrored(where), pressure);
    return true;
  };

  const onPointerDown = (e: PointerEvent<HTMLElement>) => {
    flushWheel();
    field.current?.focus({ preventScroll: true });
    e.currentTarget.setPointerCapture?.(e.pointerId);
    if (e.pointerType !== "mouse") {
      const where = at(e, false);
      const finger = where && fingers.current.take(e.pointerId);
      if (where && finger !== null && finger !== undefined) {
        touch(finger, "down", where, Math.round((e.pressure || 1) * 1000));
      }
    } else if (e.button === 0 && e.ctrlKey) {
      if (pinched("down", e.pointerId, e)) pinch.current = e.pointerId;
    } else {
      press(e);
    }
  };

  const onPointerMove = (e: PointerEvent) => {
    if (e.pointerType !== "mouse") {
      const finger = fingers.current.of(e.pointerId);
      const where = finger === undefined ? null : at(e, true);
      if (finger !== undefined && where) touch(finger, "move", where, Math.round((e.pressure || 1) * 1000));
    } else if (pinch.current === e.pointerId) {
      pinched("move", e.pointerId, e);
    } else if (e.button >= 0) {
      // A second button went down or up while one was held: the DOM calls that a move.
      if (e.buttons & BIT[e.button]) press(e);
      else release(e);
    } else {
      const now = buttons();
      const where = at(e, now !== 0);
      if (where) send({ kind: "mouse", action: now ? "move" : "hover", button: 0, buttons: now, at: where });
    }
  };

  const onPointerUp = (e: PointerEvent) => {
    if (pinch.current === e.pointerId) {
      pinched("up", e.pointerId, e);
      fingers.current.drop(e.pointerId);
      fingers.current.drop(-1 - e.pointerId);
      pinch.current = null;
      return;
    }
    if (e.pointerType !== "mouse") {
      const finger = fingers.current.of(e.pointerId);
      const where = at(e, true);
      if (finger === undefined) return;
      fingers.current.drop(e.pointerId);
      if (where) touch(finger, "up", where, 0);
      else lift();
    } else {
      release(e);
    }
  };

  /** The pointer is gone without having been let go. */
  const onPointerLost = (e: PointerEvent) => {
    const down =
      e.pointerType === "mouse"
        ? pressed.current.size > 0 || pinch.current === e.pointerId
        : fingers.current.of(e.pointerId) !== undefined;
    if (down) lift();
  };

  const onWheel = (e: WheelEvent) => {
    const where = at(e, false);
    const notches = wheelNotches(e.deltaX, e.deltaY, e.deltaMode);
    const { dx, dy } = scrollWheel(notches.dx, notches.dy, scroll);
    if (!where || (!dx && !dy)) return;
    // A burst of turns within one picture goes as one input, so none waits behind the others.
    wheel.current = addWheel(wheel.current, { at: where, dx, dy, buttons: buttons() });
    wheelTimer.current ??= setTimeout(flushWheel, WHEEL_BATCH_MS);
  };

  /** What the input method or a virtual keyboard put into the field. */
  const flush = () => {
    const box = field.current;
    if (!box?.value) return;
    type(box.value);
    box.value = "";
  };

  const onPaste = (e: ClipboardEvent) => {
    e.preventDefault();
    type(e.clipboardData.getData("text"));
  };

  useEffect(() => {
    if (!active) return forget();
    field.current?.focus({ preventScroll: true });
    const down = (e: KeyboardEvent) => {
      // A focused button of the bar is pressed with Enter or Space.
      if (e.target instanceof HTMLButtonElement) return;
      if (e.code === "ControlRight") {
        e.preventDefault();
        rightCtrl.current = true;
        return;
      }
      if (rightCtrl.current) {
        e.preventDefault();
        const what = SHORTCUTS[e.code];
        if (what && !e.repeat) shortcut.current(what);
        return;
      }
      if (e.isComposing || e.key === "Process" || e.key === "Dead") return;
      // The paste that follows brings this PC's clipboard.
      if ((e.ctrlKey || e.metaKey) && e.code === "KeyV") return;
      const what = keyPress({
        key: e.key,
        code: e.code,
        shiftKey: e.shiftKey,
        ctrlKey: e.ctrlKey,
        altKey: e.altKey,
        metaKey: e.metaKey,
        capsLock: e.getModifierState?.("CapsLock"),
      });
      if (!what) return;
      e.preventDefault();
      if ("text" in what) return type(what.text);
      keys.current.set(e.code, what.code);
      key(what.code, true, what.meta, e.repeat ? 1 : 0);
    };
    const up = (e: KeyboardEvent) => {
      if (e.code === "ControlRight") {
        rightCtrl.current = false;
        return;
      }
      const code = keys.current.get(e.code);
      if (code === undefined) return;
      keys.current.delete(e.code);
      key(code, false);
    };
    const hidden = () => {
      if (document.visibilityState === "hidden") lift();
    };
    const beat = setInterval(() => {
      if (held()) send({ kind: "held" });
    }, BEAT_MS);
    window.addEventListener("keydown", down);
    window.addEventListener("keyup", up);
    window.addEventListener("blur", lift);
    document.addEventListener("visibilitychange", hidden);
    return () => {
      clearInterval(beat);
      cancelWheel();
      window.removeEventListener("keydown", down);
      window.removeEventListener("keyup", up);
      window.removeEventListener("blur", lift);
      document.removeEventListener("visibilitychange", hidden);
    };
  }, [active, send, key, type, lift, forget, cancelWheel]);

  return {
    send,
    tap,
    /** Lifts all that is held, here and on the phone. */
    lift,
    /** The turn of the phone lifts there; what was held here is forgotten with it. */
    forget,
    back: () => tap(KEYCODE.BACK),
    surface: {
      onPointerDown,
      onPointerMove,
      onPointerUp,
      onPointerCancel: onPointerLost,
      onLostPointerCapture: onPointerLost,
      onWheel,
    },
    field: {
      ref: field,
      onPaste,
      onCompositionEnd: flush,
      onInput: (e: { nativeEvent: Event }) => {
        if (!(e.nativeEvent as InputEvent).isComposing) flush();
      },
    },
  };
}
