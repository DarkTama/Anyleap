/** Input of the screen window for a phone that lets this PC control it (SPEC-45 §8): what the
 * pointer, the wheel and the keyboard become. Field names as on the wire (`video.rs`). Pure. */
import { KEYCODE } from "./keycodes";

export type InputAction = "down" | "up" | "move" | "hover";
export interface InputPoint {
  x: number;
  y: number;
  w: number;
  h: number;
}
export type ScreenInput =
  | { kind: "touch"; finger: number; action: InputAction; at: InputPoint; pressure: number }
  | { kind: "mouse"; action: InputAction; button: number; buttons: number; at: InputPoint }
  | { kind: "wheel"; at: InputPoint; dx: number; dy: number; buttons: number }
  | { kind: "back"; down: boolean }
  | { kind: "key"; down: boolean; code: number; repeat: number; meta: number }
  | { kind: "text"; text: string }
  | { kind: "panel"; what: "notifications" | "rotate" }
  | { kind: "screen"; on: boolean }
  /** Of a Flex display only. */
  | { kind: "resize"; width: number; height: number }
  | { kind: "lift" }
  | { kind: "held" };

/** How often the window says that it still holds something. */
export const BEAT_MS = 500;
/** How long wheel turns are gathered before they go as one input: about one picture. */
export const WHEEL_BATCH_MS = 16;
/** The most notches one input may carry (the phone's limit). */
export const MAX_WHEEL = 16;
const MAX_FINGERS = 10;
/** Of one `text`, in bytes. */
const MAX_TEXT = 4000;

/** Where on the picture of `w` by `h` a pointer is, which `object-contain` shows inside `box`.
 * Outside the picture: `null`, or with `clamp` the nearest point on it. */
export function toPicture(
  clientX: number,
  clientY: number,
  box: { left: number; top: number; width: number; height: number },
  w: number,
  h: number,
  clamp = false,
): InputPoint | null {
  const scale = Math.min(box.width / w, box.height / h);
  if (!(scale > 0)) return null;
  const x = Math.floor((clientX - box.left - (box.width - w * scale) / 2) / scale);
  const y = Math.floor((clientY - box.top - (box.height - h * scale) / 2) / scale);
  if (!clamp && (x < 0 || y < 0 || x >= w || y >= h)) return null;
  return { x: Math.min(Math.max(x, 0), w - 1), y: Math.min(Math.max(y, 0), h - 1), w, h };
}

/** The second finger of a pinch: across the middle of the picture. */
export const mirrored = (at: InputPoint): InputPoint => ({ ...at, x: at.w - 1 - at.x, y: at.h - 1 - at.y });

/** A turn of the wheel in the phone's notches: right and away from the user are positive. */
export function wheelNotches(deltaX: number, deltaY: number, deltaMode: number): { dx: number; dy: number } {
  // Lines: three to a notch; pixels: a hundred.
  const per = deltaMode === 1 ? 3 : 100;
  const part = (v: number) => Math.min(Math.max(v / per, -MAX_WHEEL), MAX_WHEEL) || 0;
  return { dx: part(deltaX), dy: part(-deltaY) };
}

/** Wheel turns of one bound: the sums of notches at the newest point. */
export interface WheelTurn {
  at: InputPoint;
  dx: number;
  dy: number;
  buttons: number;
}

/** Adds a wheel turn to those waiting: sums the notches, clamped to the phone's limit. */
export function addWheel(pending: WheelTurn | null, next: WheelTurn): WheelTurn {
  if (!pending) return next;
  const clamp = (v: number) => Math.min(Math.max(v, -MAX_WHEEL), MAX_WHEEL);
  return {
    at: next.at,
    dx: clamp(pending.dx + next.dx),
    dy: clamp(pending.dy + next.dy),
    buttons: next.buttons,
  };
}

/** The mode's stored scroll preferences that change what the wheel sends to the phone. */
export interface WheelScrollPrefs {
  style: "smooth" | "paged";
  speed: "auto" | number;
}

/** Notches in one paged step, for short-video feeds. */
export const PAGE_WHEEL_NOTCHES = 3;

/** Applies the mode's stored scroll style and speed to wheel notches (SPEC-30, SPEC-45).
 * Smooth scales both axes by a manual multiplier (Auto is 1:1 without adb density facts).
 * Paged turns each vertical turn into one fixed page step and leaves horizontal wheels alone. */
export function scrollWheel(
  dx: number,
  dy: number,
  prefs?: WheelScrollPrefs,
): { dx: number; dy: number } {
  if (!prefs) return { dx, dy };
  if (prefs.style === "paged") {
    if (!dy) return { dx, dy };
    return { dx, dy: Math.sign(dy) * PAGE_WHEEL_NOTCHES };
  }
  const speed =
    prefs.speed === "auto" || !Number.isFinite(prefs.speed)
      ? 1
      : Math.min(Math.max(prefs.speed, 1), 5);
  if (speed === 1) return { dx, dy };
  const scale = (v: number) => Math.min(Math.max(v * speed, -MAX_WHEEL), MAX_WHEEL) || 0;
  return { dx: scale(dx), dy: scale(dy) };
}

/** What a button of the mouse does. Right is Back and middle is Home, as over `adb`; with Shift
 * they are the buttons themselves. */
export function mouseButton(button: number, shift: boolean): { touch: 1 | 2 | 4 } | { back: true } | { key: number } | null {
  if (button === 0) return { touch: 1 };
  if (button === 2) return shift ? { touch: 2 } : { back: true };
  if (button === 1) return shift ? { touch: 4 } : { key: KEYCODE.HOME };
  if (button === 3 || button === 4) return { key: KEYCODE.RECENTS };
  return null;
}

const NAMED: Record<string, number> = {
  Enter: 66,
  NumpadEnter: 66,
  Backspace: 67,
  Delete: 112,
  Tab: 61,
  Escape: 111,
  ArrowUp: 19,
  ArrowDown: 20,
  ArrowLeft: 21,
  ArrowRight: 22,
  Home: 122,
  End: 123,
  PageUp: 92,
  PageDown: 93,
  Insert: 124,
  ...Object.fromEntries(Array.from({ length: 12 }, (_, i) => [`F${i + 1}`, 131 + i])),
};

const PUNCTUATION: Record<string, number> = {
  Space: 62,
  Backquote: 68,
  Minus: 69,
  Equal: 70,
  BracketLeft: 71,
  BracketRight: 72,
  Backslash: 73,
  Semicolon: 74,
  Quote: 75,
  Slash: 76,
  Comma: 55,
  Period: 56,
};

/** The key of a place on the keyboard, for a chord. */
function placed(code: string): number | undefined {
  const letter = /^Key([A-Z])$/.exec(code);
  if (letter) return 29 + letter[1].charCodeAt(0) - 65;
  const digit = /^Digit([0-9])$/.exec(code);
  if (digit) return 7 + Number(digit[1]);
  return PUNCTUATION[code];
}

export interface KeyPress {
  key: string;
  code: string;
  shiftKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  metaKey: boolean;
  capsLock?: boolean;
}

/** Shift, Alt, Ctrl and Meta as Android counts them, with the left one's bit. */
function metaState(e: KeyPress): number {
  return (
    (e.shiftKey ? 0x1 | 0x40 : 0) |
    (e.altKey ? 0x2 | 0x10 : 0) |
    (e.ctrlKey ? 0x1000 | 0x2000 : 0) |
    (e.metaKey ? 0x10000 | 0x20000 : 0)
  );
}

/** What a key press is for the phone: a key, the text it types, or nothing from here (a
 * modifier alone, a character the input method still composes). */
export function keyPress(e: KeyPress): { code: number; meta: number } | { text: string } | null {
  const named = NAMED[e.code === "NumpadEnter" ? e.code : e.key];
  if (named !== undefined) return { code: named, meta: metaState(e) };
  const printable = [...e.key].length === 1;
  // AltGr comes as Ctrl with Alt and types a character of its own.
  const altGr = e.ctrlKey && e.altKey && printable && !/^[a-z0-9]$/i.test(e.key);
  if ((e.ctrlKey || e.altKey || e.metaKey) && !altGr) {
    const code = placed(e.code);
    return code === undefined ? null : { code, meta: metaState(e) };
  }
  if (!printable) return null;
  // Letters and the space as keys, so that games and shortcuts of the phone see them.
  if (/^[a-zA-Z ]$/.test(e.key)) {
    const code = e.key === " " ? 62 : 29 + e.key.toLowerCase().charCodeAt(0) - 97;
    return { code, meta: metaState(e) | (e.capsLock ? 0x100000 : 0) };
  }
  return { text: e.key };
}

/** Text in pieces the phone takes, cut between characters. NUL is left out. */
export function textPieces(text: string): string[] {
  const pieces: string[] = [];
  let piece = "";
  let bytes = 0;
  const size = new TextEncoder();
  for (const char of text.replace(/\r\n/g, "\n").split("\0").join("")) {
    const n = size.encode(char).length;
    if (bytes + n > MAX_TEXT) {
      pieces.push(piece);
      piece = "";
      bytes = 0;
    }
    piece += char;
    bytes += n;
  }
  if (piece) pieces.push(piece);
  return pieces;
}

/** One finger per pointer of the screen. */
export class Fingers {
  private taken = new Map<number, number>();

  /** The finger of this pointer, or the lowest free one; `null`: all ten are down. */
  take(pointer: number): number | null {
    const have = this.taken.get(pointer);
    if (have !== undefined) return have;
    const used = new Set(this.taken.values());
    for (let finger = 0; finger < MAX_FINGERS; finger++) {
      if (!used.has(finger)) {
        this.taken.set(pointer, finger);
        return finger;
      }
    }
    return null;
  }

  of(pointer: number): number | undefined {
    return this.taken.get(pointer);
  }

  drop(pointer: number): void {
    this.taken.delete(pointer);
  }

  clear(): void {
    this.taken.clear();
  }

  get size(): number {
    return this.taken.size;
  }
}
