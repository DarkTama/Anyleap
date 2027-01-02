import { describe, expect, it } from "vitest";
import { fitArea, fixedSize, flexSize, flexWant } from "./flexLink";
import type { CoreSettings } from "./types";

const settings = (patch: Partial<CoreSettings> = {}) =>
  ({ maxFps: 60, videoBitRate: 8_000_000, flexDisplaySize: "", ...patch }) as CoreSettings;

describe("flexSize", () => {
  it("is the area in device pixels, in multiples of 8", () => {
    expect(flexSize(803, 601, 1, 0)).toEqual([800, 600]);
    expect(flexSize(800, 600, 1.5, 0)).toEqual([1200, 896]);
  });

  it("holds the longer side to the settings' size and keeps the shape", () => {
    expect(flexSize(1600, 800, 1, 1280)).toEqual([1280, 640]);
    expect(flexSize(800, 1600, 1, 1280)).toEqual([640, 1280]);
  });

  it("stays within the phone's limits", () => {
    expect(flexSize(100, 319, 1, 0)).toEqual([320, 320]);
    expect(flexSize(320, 320, 1, 0)).toEqual([320, 320]);
    expect(flexSize(9000, 4096, 1, 0)).toEqual([4096, 4096]);
    expect(flexSize(0, 0, 1, 1280)).toEqual([320, 320]);
  });
});

describe("flexWant", () => {
  it("takes the Flex settings and nothing the phone refuses", () => {
    expect(flexWant(settings(), [1280, 720])).toEqual({
      width: 1280,
      height: 720,
      density: 0,
      fps: 60,
      bit_rate: 8_000_000,
      codec: "h264",
      home: "anyflex",
      taskbar: true,
      keep_on: true,
      restore_launcher: true,
      screen_off: false,
    });
  });

  it.each([
    [{ maxFps: 0 }, { fps: 60 }],
    [{ maxFps: 120 }, { fps: 60 }],
    [{ maxFps: 30 }, { fps: 30 }],
    [{ videoBitRate: 30_000_000 }, { bit_rate: 20_000_000 }],
    [{ videoBitRate: 100 }, { bit_rate: 500_000 }],
    [{ flexDisplaySize: "1920x1080/240" }, { density: 240 }],
    [{ flexDisplaySize: "1920x1080/10" }, { density: 72 }],
    [{ flexDisplaySize: "1920x1080/999" }, { density: 640 }],
    [{ flexHome: "phone" as const, hideVirtualTaskbar: true }, { home: "phone", taskbar: false }],
    [{ keepFlexOn: false, restoreLauncherAfterFlex: false }, { keep_on: false, restore_launcher: false }],
    [{ turnScreenOff: true }, { screen_off: true }],
  ])("%o gives %o", (patch, expected) => {
    expect(flexWant(settings(patch), [800, 600])).toMatchObject(expected);
  });

  it("reads a fixed size only when the settings name one", () => {
    expect(fixedSize("1920x1080/240")).toEqual([1920, 1080]);
    expect(fixedSize("")).toBeNull();
  });
});

describe("fitArea", () => {
  it("adds what is around the picture and keeps the picture's shape inside the screen", () => {
    expect(fitArea([800, 600], [1920, 1040], [52, 36])).toEqual([852, 636]);
    expect(fitArea([600, 1200], [1920, 1040], [52, 36])).toEqual([528, 988]);
  });
});
