import { describe, expect, it } from "vitest";
import {
  Fingers,
  PAGE_WHEEL_NOTCHES,
  addWheel,
  keyPress,
  mirrored,
  mouseButton,
  scrollWheel,
  textPieces,
  toPicture,
  wheelNotches,
  type KeyPress,
} from "./screenInput";

/** A picture of 720 by 1600 in a box of 400 by 800: scale 0.5, 20 px of bar left and right. */
const box = { left: 10, top: 0, width: 400, height: 800 };
const press = (key: string, code: string, patch: Partial<KeyPress> = {}) =>
  keyPress({ key, code, shiftKey: false, ctrlKey: false, altKey: false, metaKey: false, ...patch });

describe("where a pointer is on the picture", () => {
  it("counts from the picture, not from the box around it", () => {
    expect(toPicture(30, 0, box, 720, 1600)).toEqual({ x: 0, y: 0, w: 720, h: 1600 });
    expect(toPicture(210, 400, box, 720, 1600)).toEqual({ x: 360, y: 800, w: 720, h: 1600 });
  });

  it("is nothing beside the picture, unless it is held there", () => {
    expect(toPicture(29, 400, box, 720, 1600)).toBeNull();
    expect(toPicture(390, 400, box, 720, 1600)).toBeNull();
    expect(toPicture(0, 900, box, 720, 1600, true)).toEqual({ x: 0, y: 1599, w: 720, h: 1600 });
    expect(toPicture(0, 0, { ...box, width: 0 }, 720, 1600, true)).toBeNull();
  });

  it("puts the second finger of a pinch across the middle", () => {
    expect(mirrored({ x: 0, y: 100, w: 720, h: 1600 })).toEqual({ x: 719, y: 1499, w: 720, h: 1600 });
  });
});

describe("wheel and mouse", () => {
  it("counts notches, up and right positive, at most sixteen", () => {
    expect(wheelNotches(0, 100, 0)).toEqual({ dx: 0, dy: -1 });
    expect(wheelNotches(50, -3, 1)).toEqual({ dx: 16, dy: 1 });
    expect(wheelNotches(0, 0, 0)).toEqual({ dx: 0, dy: 0 });
  });

  it("adds the turns of one burst at the newest point, up to sixteen notches", () => {
    const at = (x: number) => ({ x, y: 2, w: 720, h: 1600 });
    const first = addWheel(null, { at: at(1), dx: 0, dy: -2, buttons: 0 });
    expect(first).toEqual({ at: at(1), dx: 0, dy: -2, buttons: 0 });
    const more = addWheel(addWheel(first, { at: at(2), dx: 1, dy: -3, buttons: 0 }), {
      at: at(3),
      dx: 0,
      dy: -12,
      buttons: 2,
    });
    expect(more).toEqual({ at: at(3), dx: 1, dy: -16, buttons: 2 });
  });

  it("scales smooth scrolling by a manual speed, leaves Auto at 1x, and clamps at 16", () => {
    expect(scrollWheel(1, -1, { style: "smooth", speed: 2 })).toEqual({ dx: 2, dy: -2 });
    expect(scrollWheel(1, -1, { style: "smooth", speed: "auto" })).toEqual({ dx: 1, dy: -1 });
    expect(scrollWheel(0.5, -0.25, { style: "smooth", speed: 1.5 })).toEqual({ dx: 0.75, dy: -0.375 });
    expect(scrollWheel(16, -16, { style: "smooth", speed: 5 })).toEqual({ dx: 16, dy: -16 });
    expect(scrollWheel(1, -1)).toEqual({ dx: 1, dy: -1 });
  });

  it("turns each vertical wheel in Paged style into one page step and passes horizontal wheels", () => {
    expect(scrollWheel(0, -1, { style: "paged", speed: "auto" })).toEqual({
      dx: 0,
      dy: -PAGE_WHEEL_NOTCHES,
    });
    expect(scrollWheel(0, 2, { style: "paged", speed: 2 })).toEqual({
      dx: 0,
      dy: PAGE_WHEEL_NOTCHES,
    });
    expect(scrollWheel(2, 0, { style: "paged", speed: "auto" })).toEqual({ dx: 2, dy: 0 });
  });

  it("maps the buttons as over adb, and Shift passes the real one", () => {
    expect(mouseButton(0, false)).toEqual({ touch: 1 });
    expect(mouseButton(2, false)).toEqual({ back: true });
    expect(mouseButton(2, true)).toEqual({ touch: 2 });
    expect(mouseButton(1, false)).toEqual({ key: 3 });
    expect(mouseButton(1, true)).toEqual({ touch: 4 });
    expect(mouseButton(4, false)).toEqual({ key: 187 });
    expect(mouseButton(7, false)).toBeNull();
  });
});

describe("the keyboard", () => {
  it("sends letters and the space as keys, with their modifiers", () => {
    expect(press("a", "KeyQ")).toEqual({ code: 29, meta: 0 });
    expect(press("Z", "KeyZ", { shiftKey: true })).toEqual({ code: 54, meta: 0x41 });
    expect(press("A", "KeyA", { capsLock: true })).toEqual({ code: 29, meta: 0x100000 });
    expect(press(" ", "Space")).toEqual({ code: 62, meta: 0 });
  });

  it("types what else is printable, also with AltGr", () => {
    expect(press("7", "Digit7")).toEqual({ text: "7" });
    expect(press("é", "Digit2")).toEqual({ text: "é" });
    expect(press("😀", "")).toEqual({ text: "😀" });
    expect(press("€", "KeyE", { ctrlKey: true, altKey: true })).toEqual({ text: "€" });
  });

  it("sends named keys and chords by their place", () => {
    expect(press("Enter", "Enter")).toEqual({ code: 66, meta: 0 });
    expect(press("Escape", "Escape")).toEqual({ code: 111, meta: 0 });
    expect(press("F12", "F12")).toEqual({ code: 142, meta: 0 });
    expect(press("c", "KeyC", { ctrlKey: true })).toEqual({ code: 31, meta: 0x3000 });
    expect(press("1", "Digit1", { altKey: true })).toEqual({ code: 8, meta: 0x12 });
    expect(press("ArrowLeft", "ArrowLeft", { metaKey: true })).toEqual({ code: 21, meta: 0x30000 });
  });

  it("sends nothing for a modifier alone", () => {
    expect(press("Shift", "ShiftLeft", { shiftKey: true })).toBeNull();
    expect(press("Control", "ControlLeft", { ctrlKey: true })).toBeNull();
    expect(press("CapsLock", "CapsLock")).toBeNull();
  });
});

describe("text", () => {
  it("is cut between characters into pieces the phone takes, without NUL", () => {
    expect(textPieces("a\r\nb\0c")).toEqual(["a\nbc"]);
    expect(textPieces("")).toEqual([]);
    const pieces = textPieces("é".repeat(2001));
    expect(pieces.map((p) => p.length)).toEqual([2000, 1]);
  });
});

describe("fingers", () => {
  it("gives each pointer the lowest free finger, at most ten", () => {
    const fingers = new Fingers();
    for (let p = 0; p < 10; p++) expect(fingers.take(100 + p)).toBe(p);
    expect(fingers.take(200)).toBeNull();
    expect(fingers.take(103)).toBe(3);
    fingers.drop(103);
    expect(fingers.take(200)).toBe(3);
    fingers.clear();
    expect(fingers.size).toBe(0);
  });
});
