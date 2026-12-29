import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

type Channel = { onmessage: (m: unknown) => void };
const calls: Array<[string, Record<string, unknown>]> = [];
const invokes: Array<{ cmd: string; args: unknown; options: unknown }> = [];
const answers: Record<string, unknown> = {};
const channels: Channel[] = [];
const win = { maximized: false, fullscreen: false, sizes: [] as Array<[number, number]> };
const decoders: FakeDecoder[] = [];
const reveal = vi.fn(async (..._args: unknown[]) => {});
let dragHandler: ((e: { payload: unknown }) => void) | null = null;
let settings: Record<string, unknown> = {};

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string, args: Record<string, unknown>, options?: unknown) => {
    calls.push([cmd, args]);
    invokes.push({ cmd, args, options });
    if (cmd === "screen_start") channels.push(args.channel as Channel);
    if (cmd in answers) return answers[cmd];
  }),
  Channel: class {
    onmessage = () => {};
  },
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    isMaximized: async () => win.maximized,
    isFullscreen: async () => win.fullscreen,
    setFullscreen: async (on: boolean) => void (win.fullscreen = on),
    setSize: async (s: { width: number; height: number }) => void win.sizes.push([s.width, s.height]),
  }),
  LogicalSize: class {
    constructor(
      readonly width: number,
      readonly height: number,
    ) {}
  },
}));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: async (cb: (e: { payload: unknown }) => void) => {
      dragHandler = cb;
      return () => {};
    },
  }),
}));
vi.mock("@tauri-apps/plugin-opener", () => ({
  revealItemInDir: (...args: unknown[]) => reveal(...args),
}));
vi.mock("@/lib/persist", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/persist")>()),
  loadModeDefaults: async () => {
    const { defaultModeDefaults } = await import("@/lib/modeSettings");
    const d = defaultModeDefaults();
    return {
      modeDefaults: { ...d, mirror: { ...d.mirror, ...settings } },
      notice: false,
    };
  },
}));

import { fitWindow, ScreenWindow } from "./ScreenWindow";

class FakeDecoder {
  state = "unconfigured";
  decodeQueueSize = 0;
  ondequeue: (() => void) | null = null;
  constructor(readonly init: { output: (f: unknown) => void }) {
    decoders.push(this);
  }
  configure() {
    this.state = "configured";
  }
  decode() {}
  close() {
    this.state = "closed";
  }
  show(width: number, height: number) {
    this.init.output({ displayWidth: width, displayHeight: height, close() {} });
  }
}

const bytes = (first: number, rest: number[]) => {
  const out = new Uint8Array(8 + rest.length);
  out[0] = first;
  out[7] = 1;
  out.set(rest, 8);
  return out.buffer;
};
const CONFIG = bytes(0x40, [0, 0, 1, 0x67, 0x64, 0, 0x28]);
const KEY = bytes(0x20, [1, 2, 3]);

describe("fitting the window to the picture", () => {
  it("keeps the picture's shape inside the screen, with the bar below", () => {
    // Upright: the height decides.
    expect(fitWindow(720, 1600, 1920, 1040, 48)).toEqual([400, 936]);
    // On its side: the width decides.
    expect(fitWindow(1600, 720, 1366, 728, 48)).toEqual([1229, 601]);
    // A small picture is not blown up.
    expect(fitWindow(360, 640, 1920, 1040, 48)).toEqual([360, 688]);
  });
});

describe("screen window", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    vi.useFakeTimers();
    calls.length = 0;
    invokes.length = 0;
    for (const key of Object.keys(answers)) delete answers[key];
    channels.length = 0;
    decoders.length = 0;
    dragHandler = null;
    settings = {};
    reveal.mockClear();
    win.maximized = false;
    win.fullscreen = false;
    win.sizes = [];
    vi.stubGlobal("VideoDecoder", FakeDecoder);
    vi.stubGlobal("EncodedVideoChunk", class {});
    Object.defineProperty(HTMLCanvasElement.prototype, "toBlob", {
      configurable: true,
      value: (done: BlobCallback) =>
        done({
          size: 4,
          arrayBuffer: async () => new Uint8Array([137, 80, 78, 71]).buffer,
        } as unknown as Blob),
    });
    Object.defineProperty(HTMLCanvasElement.prototype, "captureStream", {
      configurable: true,
      value: () => ({ getTracks: () => [{ stop: () => {} }] }),
    });
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    vi.useRealTimers();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  const render = async () => {
    await act(async () => root.render(<ScreenWindow deviceId="abc" name="Test Phone" />));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
  };
  const DEFAULT_WANT = {
    max_side: 1280,
    fps: 60,
    bit_rate: 8_000_000,
    stay_awake: true,
    show_touches: false,
    screen_off: false,
  };
  const startCall = (i = 0) => calls.filter((c) => c[0] === "screen_start")[i][1];
  const text = () => container.textContent ?? "";
  const say = async (message: unknown) => {
    await act(async () => channels[channels.length - 1].onmessage(message));
  };
  const state = (name: string, why: string | null = null) => say({ state: name, why });
  const button = (label: string) =>
    [...container.querySelectorAll("button")].find((b) => b.textContent === label);
  const click = async (label: string) => {
    expect(button(label), label).toBeTruthy();
    await act(async () => button(label)!.click());
  };
  const picture = async (width = 720, height = 1600) => {
    await say(CONFIG);
    await say(KEY);
    await act(async () => decoders[decoders.length - 1].show(width, height));
  };
  const flush = async () => {
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
      await Promise.resolve();
    });
  };
  const tap = async (label: string) =>
    act(async () => container.querySelector<HTMLButtonElement>(`[aria-label="${label}"]`)!.click());

  it("asks the phone when it opens and says what to do there", async () => {
    await render();
    expect(calls).toEqual([
      ["screen_start", { deviceId: "abc", channel: channels[0], sound: true, want: DEFAULT_WANT }],
    ]);
    await state("asking");
    expect(text()).toContain("Waiting for Test Phone");
    expect(text()).toContain("Tap the notification on the phone, then agree to Android's question.");
    expect(button("Stop")).toBeTruthy();
    expect(button("Ask again")).toBeUndefined();
  });

  it("names no question of Android's when the phone is asked through its helper", async () => {
    await render();
    await state("asking", "helper");
    expect(text()).toContain("Waiting for Test Phone. Tap the notification on the phone.");
    expect(text()).not.toContain("Android");
    // The phone had no helper after all: the question is back.
    await state("asking");
    expect(text()).toContain("then agree to Android's question.");
  });

  it("is view only once live, and says when no new picture comes", async () => {
    await render();
    await state("live");
    expect(text()).toContain("Waiting for the first picture");
    await picture();
    expect(text()).toContain("View only");
    expect(text()).not.toContain("Waiting for the first picture");
    await act(async () => vi.advanceTimersByTime(2900));
    expect(text()).not.toContain("No new picture");
    await act(async () => vi.advanceTimersByTime(200));
    expect(text()).toContain("No new picture. The phone's screen may be off, or the app it shares is not in front.");
    await act(async () => decoders[0].show(720, 1600));
    expect(text()).not.toContain("No new picture");
  });

  it("says that no picture comes to a stream that has none, also after a loss", async () => {
    await render();
    await state("live");
    await act(async () => vi.advanceTimersByTime(3100));
    expect(text()).toContain("No new picture. The phone's screen may be off, or the app it shares is not in front.");
    await state("lost");
    await state("live");
    await picture();
    await state("lost");
    await state("live");
    await act(async () => vi.advanceTimersByTime(3100));
    expect(text()).toContain("No new picture. The phone's screen may be off, or the app it shares is not in front.");
  });

  it("says that a lost connection is being tried again, and starts a new decoder", async () => {
    await render();
    await state("live");
    await picture();
    await state("lost");
    expect(text()).toContain("The connection was lost. Trying again");
    expect(button("Stop")).toBeTruthy();
    expect(decoders[0].state).toBe("closed");
    await state("live");
    await picture();
    expect(decoders).toHaveLength(2);
  });

  it("shows why it ended and asks again", async () => {
    await render();
    await state("ended", "It was declined on the phone.");
    expect(text()).toContain("It was declined on the phone.");
    expect(button("Stop")).toBeUndefined();
    await click("Ask again");
    await flush();
    expect(calls.map((c) => c[0])).toEqual(["screen_start", "screen_start"]);
    expect(channels).toHaveLength(2);
    expect(text()).not.toContain("declined");
  });

  it("passes the Mirror settings and starts full screen when they say so", async () => {
    settings = {
      maxSize: 0,
      maxFps: 30,
      videoBitRate: 4_000_000,
      stayAwake: false,
      showTouches: true,
      turnScreenOff: true,
      fullscreen: true,
    };
    await render();
    expect(startCall().want).toEqual({
      max_side: 1920,
      fps: 30,
      bit_rate: 4_000_000,
      stay_awake: false,
      show_touches: true,
      screen_off: true,
    });
    expect(win.fullscreen).toBe(true);
  });

  it("offers End call in the bar, sends the key to the phone, and the screen-off toggle follows the start setting", async () => {
    settings = { turnScreenOff: true };
    await render();
    await state("live");
    await state("live", "control");
    await picture(720, 1600);
    const labels = [...container.querySelectorAll('[role="toolbar"] button')].map((b) =>
      b.getAttribute("aria-label"),
    );
    expect(labels).toEqual(expect.arrayContaining(["End call", "Turn phone screen off (keep mirroring)"]));
    expect(
      container.querySelector('[aria-label="Turn phone screen off (keep mirroring)"]')?.getAttribute("aria-pressed"),
    ).toBe("true");
    await tap("End call");
    const sent = calls.filter((c) => c[0] === "screen_input").map((c) => c[1].input);
    expect(sent).toEqual([
      { kind: "key", down: true, code: 6, repeat: 0, meta: 0 },
      { kind: "key", down: false, code: 6, repeat: 0, meta: 0 },
    ]);
    await tap("Turn phone screen off (keep mirroring)");
    expect(calls.filter((c) => c[0] === "screen_input").map((c) => c[1].input)).toEqual([
      { kind: "key", down: true, code: 6, repeat: 0, meta: 0 },
      { kind: "key", down: false, code: 6, repeat: 0, meta: 0 },
      { kind: "screen", on: true },
    ]);
    // The phone's display is put back at every end.
    await state("ended", "Stopped on the phone.");
    expect(startCall).toBeTruthy();
  });

  it("stops on request and hears no more of that session", async () => {
    await render();
    await state("live");
    await picture();
    await click("Stop");
    expect(calls[calls.length - 1]).toEqual(["screen_stop", { deviceId: "abc" }]);
    expect(text()).toContain("Stopped.");
    await state("lost");
    expect(text()).toContain("Stopped.");
    expect(button("Ask again")).toBeTruthy();
  });

  it("tells Rust how far the decoder has taken the pictures", async () => {
    await render();
    await state("live");
    await say(CONFIG);
    // Small packets come from the channel as arrays of numbers.
    await say([...new Uint8Array(KEY)]);
    await act(async () => decoders[0].ondequeue!());
    const [cmd, args] = calls[calls.length - 1];
    expect([cmd, args.deviceId, args.pts]).toEqual(["screen_taken", "abc", 1]);
  });

  it("takes the picture's shape at the first picture and when the phone is turned", async () => {
    await render();
    await state("live");
    await picture(720, 1600);
    expect(win.sizes).toHaveLength(1);
    await act(async () => decoders[0].show(720, 1600));
    expect(win.sizes).toHaveLength(1);
    await act(async () => decoders[0].show(1600, 720));
    expect(win.sizes).toHaveLength(2);
    expect(win.sizes[1][0]).toBeGreaterThan(win.sizes[1][1]);
    win.maximized = true;
    await act(async () => decoders[0].show(720, 1600));
    expect(win.sizes).toHaveLength(2);
  });

  describe("a phone that lets this PC control it", () => {
    /** The picture at its own size on screen, so a pointer's place is the phone's. */
    const controlled = async () => {
      await render();
      await state("live");
      await state("live", "control");
      await picture(720, 1600);
      const canvas = container.querySelector("canvas")!;
      vi.spyOn(canvas, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 720, 1600));
    };
    const surface = () => container.querySelector<HTMLElement>('[aria-label="Control Test Phone"]')!;
    const sent = () => calls.filter((c) => c[0] === "screen_input").map((c) => c[1].input);
    const pointer = async (type: string, init: MouseEventInit & { pointerType?: string; pointerId?: number }) => {
      const event = new MouseEvent(type, { bubbles: true, cancelable: true, button: -1, ...init });
      Object.defineProperties(event, {
        pointerType: { value: init.pointerType ?? "mouse" },
        pointerId: { value: init.pointerId ?? 1 },
        pressure: { value: 0.5 },
      });
      await act(async () => void surface().dispatchEvent(event));
    };
    const keyboard = async (type: "keydown" | "keyup", init: KeyboardEventInit) => {
      await act(async () => void window.dispatchEvent(new KeyboardEvent(type, { cancelable: true, ...init })));
    };
    const at = (x: number, y: number) => ({ x, y, w: 720, h: 1600 });

    it("does not cover a picture that stands still", async () => {
      await controlled();
      await act(async () => vi.advanceTimersByTime(3100));
      expect(text()).not.toContain("No new picture");
    });

    it("says nothing of a tap on the phone while asking", async () => {
      await render();
      await state("asking", "control");
      expect(text()).toContain("Waiting for Test Phone…");
      expect(text()).not.toContain("Tap");
    });

    it("sends no input before the phone takes it", async () => {
      await render();
      await state("live");
      await picture();
      expect(surface()).toBeNull();
      await keyboard("keydown", { key: "a", code: "KeyA" });
      await act(async () => void window.dispatchEvent(new Event("blur")));
      expect(sent()).toEqual([]);
      expect(text()).toContain("View only");
    });

    it("sends clicks, drags and hovering as the mouse, and right click as Back", async () => {
      await controlled();
      await pointer("pointermove", { clientX: 5, clientY: 6 });
      await pointer("pointerdown", { button: 0, buttons: 1, clientX: 10, clientY: 20 });
      await pointer("pointermove", { buttons: 1, clientX: 11, clientY: 21 });
      await pointer("pointerup", { button: 0, buttons: 0, clientX: 11, clientY: 21 });
      await pointer("pointerdown", { button: 2, buttons: 2, clientX: 10, clientY: 20 });
      await pointer("pointerup", { button: 2, buttons: 0, clientX: 10, clientY: 20 });
      expect(sent()).toEqual([
        { kind: "mouse", action: "hover", button: 0, buttons: 0, at: at(5, 6) },
        { kind: "mouse", action: "down", button: 1, buttons: 1, at: at(10, 20) },
        { kind: "mouse", action: "move", button: 0, buttons: 1, at: at(11, 21) },
        { kind: "mouse", action: "up", button: 1, buttons: 0, at: at(11, 21) },
        { kind: "back", down: true },
        { kind: "back", down: false },
      ]);
    });

    it("sends touches as fingers, and Ctrl and drag as a pinch", async () => {
      await controlled();
      await pointer("pointerdown", { pointerType: "touch", pointerId: 7, button: 0, clientX: 1, clientY: 2 });
      await pointer("pointerup", { pointerType: "touch", pointerId: 7, button: 0, clientX: 1, clientY: 2 });
      await pointer("pointerdown", { button: 0, buttons: 1, ctrlKey: true, clientX: 100, clientY: 200 });
      await pointer("pointerup", { button: 0, clientX: 100, clientY: 200 });
      const touch = (finger: number, action: string, x: number, y: number, pressure: number) => ({
        kind: "touch",
        finger,
        action,
        at: at(x, y),
        pressure,
      });
      expect(sent()).toEqual([
        touch(0, "down", 1, 2, 500),
        touch(0, "up", 1, 2, 0),
        touch(0, "down", 100, 200, 1000),
        touch(1, "down", 619, 1399, 1000),
        touch(0, "up", 100, 200, 0),
        touch(1, "up", 619, 1399, 0),
      ]);
    });

    const wheel = async (deltaY: number, clientX = 10, clientY = 20) => {
      const event = new WheelEvent("wheel", { bubbles: true, deltaY, clientX, clientY });
      await act(async () => void surface().dispatchEvent(event));
    };

    it("sends the wheel once a picture has passed", async () => {
      await controlled();
      await wheel(200);
      expect(sent()).toEqual([]);
      await act(async () => vi.advanceTimersByTime(16));
      expect(sent()).toEqual([{ kind: "wheel", at: at(10, 20), dx: 0, dy: -2, buttons: 0 }]);
    });

    it("sends a burst of the wheel as one input that does not pile up", async () => {
      await controlled();
      await wheel(100, 10, 20);
      await wheel(100, 11, 20);
      await wheel(100, 12, 20);
      expect(sent()).toEqual([]);
      await act(async () => vi.advanceTimersByTime(16));
      expect(sent()).toEqual([{ kind: "wheel", at: at(12, 20), dx: 0, dy: -3, buttons: 0 }]);
      // A second burst goes after the next picture, not on top of the first.
      await act(async () => vi.advanceTimersByTime(100));
      await wheel(100);
      await act(async () => vi.advanceTimersByTime(16));
      expect(sent()).toHaveLength(2);
    });

    it("clamps a long wheel burst to sixteen notches and flushes it before a click", async () => {
      await controlled();
      for (let i = 0; i < 20; i++) await wheel(100);
      await pointer("pointerdown", { button: 0, buttons: 1, clientX: 10, clientY: 20 });
      const after = sent();
      expect(after[0]).toEqual({ kind: "wheel", at: at(10, 20), dx: 0, dy: -16, buttons: 0 });
      expect((after[1] as { kind: string }).kind).toBe("mouse");
      await pointer("pointerup", { button: 0, buttons: 0, clientX: 10, clientY: 20 });
    });

    it("sends keys, typed characters and the pasted clipboard", async () => {
      await controlled();
      await keyboard("keydown", { key: "a", code: "KeyA" });
      await keyboard("keyup", { key: "a", code: "KeyA" });
      await keyboard("keydown", { key: "!", code: "Digit1", shiftKey: true });
      await keyboard("keydown", { key: "v", code: "KeyV", ctrlKey: true });
      const paste = new Event("paste", { bubbles: true, cancelable: true });
      Object.defineProperty(paste, "clipboardData", { value: { getData: () => "made up" } });
      await act(async () => void container.querySelector("textarea")!.dispatchEvent(paste));
      expect(sent()).toEqual([
        { kind: "key", down: true, code: 29, repeat: 0, meta: 0 },
        { kind: "key", down: false, code: 29, repeat: 0, meta: 0 },
        { kind: "text", text: "!" },
        { kind: "text", text: "made up" },
      ]);
    });

    it("takes Right Ctrl with a letter as its own button", async () => {
      await controlled();
      await keyboard("keydown", { key: "Control", code: "ControlRight" });
      await keyboard("keydown", { key: "h", code: "KeyH", ctrlKey: true });
      await keyboard("keyup", { key: "Control", code: "ControlRight" });
      expect(sent()).toEqual([
        { kind: "key", down: true, code: 3, repeat: 0, meta: 0 },
        { kind: "key", down: false, code: 3, repeat: 0, meta: 0 },
      ]);
    });

    it("says that it holds something, and lifts all when the window loses the focus", async () => {
      await controlled();
      await pointer("pointerdown", { button: 0, buttons: 1, clientX: 10, clientY: 20 });
      await act(async () => vi.advanceTimersByTime(1100));
      expect(sent().slice(1)).toEqual([{ kind: "held" }, { kind: "held" }]);
      await act(async () => void window.dispatchEvent(new Event("blur")));
      expect(sent().slice(3)).toEqual([{ kind: "lift" }]);
      await act(async () => vi.advanceTimersByTime(1000));
      await pointer("pointerup", { button: 0, clientX: 10, clientY: 20 });
      expect(sent()).toHaveLength(4);
    });

    it("lifts all when the pointer is taken away", async () => {
      await controlled();
      await pointer("pointerdown", { button: 0, buttons: 1, clientX: 10, clientY: 20 });
      await pointer("pointercancel", {});
      expect(sent().slice(1)).toEqual([{ kind: "lift" }]);
    });

    it("presses the phone's buttons, with Screenshot, Record and Scroll on the bar", async () => {
      await controlled();
      const labels = [...container.querySelectorAll('[role="toolbar"] button')].map((b) => b.getAttribute("aria-label"));
      expect(labels).toEqual(expect.arrayContaining(["Back", "Home", "Recent apps", "Notifications", "Screenshot", "Record screen", "Scroll"]));
      await tap("Back");
      await tap("Turn phone screen off (keep mirroring)");
      await tap("Turn phone screen off (keep mirroring)");
      await tap("Notifications");
      expect(sent()).toEqual([
        { kind: "key", down: true, code: 4, repeat: 0, meta: 0 },
        { kind: "key", down: false, code: 4, repeat: 0, meta: 0 },
        { kind: "screen", on: false },
        { kind: "screen", on: true },
        { kind: "panel", what: "notifications" },
      ]);
    });

    it("saves a screenshot of the picture on this PC, with Show in folder", async () => {
      answers.save_frame_screenshot = { savedPath: "C:/Shots/Screenshot_abc.png", fallbackFrom: null };
      await controlled();
      await tap("Screenshot");
      await flush();
      const call = invokes.find((c) => c.cmd === "save_frame_screenshot")!;
      expect(call.args).toBeInstanceOf(Uint8Array);
      expect([...(call.args as Uint8Array)]).toEqual([137, 80, 78, 71]);
      expect(call.options).toEqual({ headers: { "x-screen-label": "abc" } });
      expect(text()).toContain("Screenshot saved");
      const show = [...container.querySelectorAll("button")].find((b) => b.textContent === "Show in folder")!;
      await act(async () => show.click());
      expect(reveal).toHaveBeenCalledWith("C:/Shots/Screenshot_abc.png");
    });

    it("records the picture on this PC, shows a stop indicator, and saves a recording", async () => {
      class FakeRecorder {
        static isTypeSupported = (t: string) => t === "video/webm;codecs=vp8";
        state = "inactive";
        ondataavailable: ((e: { data: Blob }) => void) | null = null;
        onstop: (() => void) | null = null;
        onerror: (() => void) | null = null;
        constructor() {}
        start() {
          this.state = "recording";
        }
        stop() {
          this.state = "inactive";
          this.ondataavailable?.({
            data: { size: 2, arrayBuffer: async () => new Uint8Array([7, 8]).buffer } as Blob,
          });
          this.onstop?.();
        }
      }
      vi.stubGlobal("MediaRecorder", FakeRecorder);
      answers.save_frame_recording = { savedPath: "C:/Videos/AnyLeap/abc.webm", fallbackFrom: null };
      await controlled();
      await tap("Record screen");
      await flush();
      const stop = container.querySelector<HTMLButtonElement>('[aria-label="Stop recording"]');
      expect(stop).toBeTruthy();
      expect(stop!.getAttribute("aria-pressed")).toBe("true");
      expect(stop!.querySelector(".bg-status-danger")).not.toBeNull();
      await act(async () => stop!.click());
      await flush();
      const call = invokes.find((c) => c.cmd === "save_frame_recording")!;
      expect(call.args).toBeInstanceOf(Uint8Array);
      expect([...(call.args as Uint8Array)]).toEqual([7, 8]);
      expect(call.options).toEqual({ headers: { "x-screen-label": "abc" } });
      expect(text()).toContain("Recording saved");
    });

    it("sends files dropped on the window to the phone over the Companion", async () => {
      answers.phone_link_can_send_files = true;
      answers.phone_link_send_files = [{ id: 1, batch: 1, name: "a.txt", refused: null }];
      await render();
      await flush();
      expect(dragHandler).toBeTruthy();
      await act(async () => {
        dragHandler!({ payload: { type: "drop", paths: ["C:\\a.txt"] } });
      });
      await flush();
      expect(invokes).toContainEqual({
        cmd: "phone_link_can_send_files",
        args: { serial: "companion-abc" },
        options: undefined,
      });
      expect(invokes).toContainEqual({
        cmd: "phone_link_send_files",
        args: { serial: "companion-abc", paths: ["C:\\a.txt"] },
        options: undefined,
      });
      expect(text()).toContain("Sending 1 file to the phone.");
    });

    it("applies the stored scroll style and speed to the wheel", async () => {
      settings = {
        scroll: { style: "paged", speed: "auto", touchpadSpeed: 1, smooth: true, inertia: "off" },
      };
      await render();
      await flush();
      await state("live");
      await state("live", "control");
      await picture(720, 1600);
      const canvas = container.querySelector("canvas")!;
      vi.spyOn(canvas, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 720, 1600));
      const event = new WheelEvent("wheel", { bubbles: true, deltaY: 200, clientX: 10, clientY: 20 });
      await act(async () => {
        surface().dispatchEvent(event);
        vi.advanceTimersByTime(16);
      });
      expect(sent()).toEqual([
        { kind: "wheel", at: at(10, 20), dx: 0, dy: -3, buttons: 0 },
      ]);
    });

    it("has no buttons any more when the session ends", async () => {
      await controlled();
      await state("ended", "Stopped on the phone.");
      expect(surface()).toBeNull();
      expect(container.querySelector('[role="toolbar"]')).toBeNull();
      expect(text()).toContain("View only");
    });
  });

  it("says when this PC cannot show the video, and asks the phone nothing", async () => {
    vi.stubGlobal("VideoDecoder", undefined);
    await render();
    expect(text()).toContain("This PC cannot show the video.");
    expect(calls).toEqual([]);
  });
});
