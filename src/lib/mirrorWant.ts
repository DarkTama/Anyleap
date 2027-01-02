/** What the helper-backed Mirror window asks the phone for (SPEC-45): the picture size and
 * rate from the Mirror mode's settings, and the phone-side switches. The bounds are those of
 * `check_screen` in `video.rs` and the helper's `MirrorWant.parse`; a stored value never
 * blocks a window, it is held to the limits. */
import type { CoreSettings } from "./types";

export interface MirrorWantWire {
  max_side: number;
  fps: number;
  bit_rate: number;
  stay_awake: boolean;
  show_touches: boolean;
  screen_off: boolean;
}

/** Of the picture's longer side, in pixels (`max_size` of the mirror server). */
export const MIRROR_SIDE = { min: 640, max: 1920 } as const;
export const MIRROR_FPS = { min: 1, max: 60 } as const;
export const MIRROR_BIT_RATE = { min: 500_000, max: 20_000_000 } as const;

const clamp = (value: number, min: number, max: number) => Math.min(max, Math.max(min, value));

/** 0 means the phone's own (native) size: the largest the helper accepts. */
export function mirrorSide(maxSize: number): number {
  if (!Number.isFinite(maxSize) || maxSize <= 0) return MIRROR_SIDE.max;
  return clamp(Math.round(maxSize), MIRROR_SIDE.min, MIRROR_SIDE.max);
}

export function mirrorFps(maxFps: number): number {
  if (!Number.isFinite(maxFps) || maxFps <= 0) return MIRROR_FPS.max;
  return clamp(Math.round(maxFps), MIRROR_FPS.min, MIRROR_FPS.max);
}

export function mirrorBitRate(bitRate: number): number {
  if (!Number.isFinite(bitRate) || bitRate <= 0) return 8_000_000;
  return clamp(Math.round(bitRate), MIRROR_BIT_RATE.min, MIRROR_BIT_RATE.max);
}

export function mirrorWant(
  settings: Pick<
    CoreSettings,
    "maxSize" | "maxFps" | "videoBitRate" | "stayAwake" | "showTouches" | "turnScreenOff"
  >,
): MirrorWantWire {
  return {
    max_side: mirrorSide(settings.maxSize),
    fps: mirrorFps(settings.maxFps),
    bit_rate: mirrorBitRate(settings.videoBitRate),
    stay_awake: settings.stayAwake ?? false,
    show_touches: settings.showTouches ?? false,
    // Only the phone can tell whether this PC may control it; the phone drops the wish then.
    screen_off: settings.turnScreenOff ?? false,
  };
}
