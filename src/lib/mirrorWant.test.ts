import { describe, expect, it } from "vitest";
import type { CoreSettings } from "./types";
import { mirrorWant } from "./mirrorWant";

const settings = (patch: Partial<CoreSettings> = {}) =>
  ({
    maxSize: 1280,
    maxFps: 60,
    videoBitRate: 8_000_000,
    stayAwake: true,
    showTouches: false,
    turnScreenOff: false,
    ...patch,
  }) as CoreSettings;

describe("mirrorWant", () => {
  it("takes the Mirror settings as they are within the helper's limits", () => {
    expect(
      mirrorWant(
        settings({
          maxSize: 1600,
          maxFps: 30,
          videoBitRate: 4_000_000,
          stayAwake: true,
          showTouches: true,
          turnScreenOff: true,
        }),
      ),
    ).toEqual({
      max_side: 1600,
      fps: 30,
      bit_rate: 4_000_000,
      stay_awake: true,
      show_touches: true,
      screen_off: true,
    });
  });

  it("takes native size (0) as the largest the helper starts at", () => {
    expect(mirrorWant(settings({ maxSize: 0 })).max_side).toBe(1920);
  });

  it.each([
    [{ maxSize: 1 }, { max_side: 640 }],
    [{ maxSize: 640 }, { max_side: 640 }],
    [{ maxSize: 1920 }, { max_side: 1920 }],
    [{ maxSize: 9000 }, { max_side: 1920 }],
    [{ maxSize: -5 }, { max_side: 1920 }],
    [{ maxFps: 0 }, { fps: 60 }],
    [{ maxFps: -1 }, { fps: 60 }],
    [{ maxFps: 1 }, { fps: 1 }],
    [{ maxFps: 120 }, { fps: 60 }],
    [{ videoBitRate: 0 }, { bit_rate: 8_000_000 }],
    [{ videoBitRate: 100 }, { bit_rate: 500_000 }],
    [{ videoBitRate: 30_000_000 }, { bit_rate: 20_000_000 }],
    [{ stayAwake: false, showTouches: true, turnScreenOff: true }, {
      stay_awake: false,
      show_touches: true,
      screen_off: true,
    }],
  ])("%o gives %o", (patch, expected) => {
    expect(mirrorWant(settings(patch))).toMatchObject(expected);
  });

  it("sends false for absent optional switches", () => {
    const bare = { maxSize: 1280, maxFps: 60, videoBitRate: 8_000_000 } as CoreSettings;
    expect(mirrorWant(bare)).toMatchObject({
      stay_awake: false,
      show_touches: false,
      screen_off: false,
    });
  });
});
