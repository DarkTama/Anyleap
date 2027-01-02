/** Flex without `adb` (SPEC-45 §8): what the phone is asked with, from the window's picture area
 * and the Flex settings. The limits are those of `check_flex` in `video.rs`. */
import type { CoreSettings } from "./types";

export interface FlexWant {
  width: number;
  height: number;
  /** 0: the mirror server's own for a Flex. */
  density: number;
  fps: number;
  bit_rate: number;
  codec: "h264";
  home: "anyflex" | "phone";
  taskbar: boolean;
  keep_on: boolean;
  restore_launcher: boolean;
  screen_off: boolean;
}

export type FlexFollow =
  | { action: "none" | "resize" | "restart" }
  | { action: "swap"; width: number; height: number };

const clamp = (value: number, min: number, max: number) => Math.min(max, Math.max(min, value));
/** Of each side of the display. */
export const FLEX_SIDE = { min: 320, max: 4096 } as const;

/** The display for a picture area of `width` by `height` CSS pixels: the area in device pixels,
 * its longer side at most `maxSize` (0: no limit of the settings), each side within the limits
 * and a multiple of 8, as encoders like it. */
export function flexSize(width: number, height: number, dpr: number, maxSize: number): [number, number] {
  const [w, h] = [width * dpr, height * dpr];
  const longest = Math.max(w, h, 1);
  const scale = maxSize > 0 ? Math.min(1, maxSize / longest) : 1;
  const side = (px: number) => clamp(Math.floor((px * scale) / 8) * 8, FLEX_SIDE.min, FLEX_SIDE.max);
  return [side(w), side(h)];
}

/** The fixed size of the settings ("WxH/dpi"), or null when the display follows the window. */
export function fixedSize(flexDisplaySize: string): [number, number] | null {
  const found = /^(\d+)x(\d+)/.exec(flexDisplaySize);
  return found ? [Number(found[1]), Number(found[2])] : null;
}

export function flexWant(settings: CoreSettings, [width, height]: [number, number]): FlexWant {
  const density = Number(/\/(\d+)$/.exec(settings.flexDisplaySize ?? "")?.[1] ?? 0);
  return {
    width,
    height,
    density: density ? clamp(density, 72, 640) : 0,
    fps: clamp(settings.maxFps || 60, 1, 60),
    bit_rate: clamp(settings.videoBitRate || 8_000_000, 500_000, 20_000_000),
    codec: "h264",
    home: settings.flexHome ?? "anyflex",
    taskbar: !settings.hideVirtualTaskbar,
    keep_on: settings.keepFlexOn ?? true,
    restore_launcher: settings.restoreLauncherAfterFlex ?? true,
    screen_off: settings.turnScreenOff ?? false,
  };
}

/** The window's inner size for a picture area of `width` by `height` with `chrome` around it,
 * inside the screen with its shape kept. */
export function fitArea(
  [width, height]: [number, number],
  [screenW, screenH]: [number, number],
  [chromeW, chromeH]: [number, number],
): [number, number] {
  const scale = Math.min((screenW * 0.95 - chromeW) / width, (screenH * 0.95 - chromeH) / height, 1);
  return [Math.round(width * scale + chromeW), Math.round(height * scale + chromeH)];
}
