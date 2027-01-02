import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

type Channel = { onmessage: (m: unknown) => void };
const calls: Array<[string, Record<string, unknown>]> = [];
const channels: Channel[] = [];
const decoders: FakeDecoder[] = [];
const win = {
  maximized: false,
  minimized: false,
  fullscreen: false,
  closed: 0,
  sizes: [] as Array<[number, number]>,
  askAgain: () => {},
};
let follow: unknown = { action: "none" };
let settings: Record<string, unknown> = {};
/** What the other commands answer. */
let answers: Record<string, unknown> = {};
/** The picture's place in the window, in CSS pixels. */
let place = { width: 960, height: 600 };
let resized: () => void = () => {};
let dragHandler: ((e: { payload: unknown }) => void) | null = null;
const reveal = vi.fn(async (..._args: unknown[]) => {});

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string, args: Record<string, unknown>) => {
    calls.push([cmd, args]);
    if (cmd === "flex_link_start") channels.push(args.channel as Channel);
    if (cmd === "flex_link_follow") return follow;
    return answers[cmd];
  }),
  Channel: class {
    onmessage = () => {};
  },
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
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
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    isMaximized: async () => win.maximized,
    isMinimized: async () => win.minimized,
    isFullscreen: async () => win.fullscreen,
    setFullscreen: async (on: boolean) => void (win.fullscreen = on),
    setSize: async (s: { width: number; height: number }) => void win.sizes.push([s.width, s.height]),
    toggleMaximize: async () => void (win.maximized = !win.maximized),
    minimize: async () => {},
    close: async () => void win.closed++,
    startDragging: async () => {},
    listen: async (_: string, heard: () => void) => {
      win.askAgain = heard;
      return () => {};
    },
  }),
  LogicalSize: class {
    constructor(
      readonly width: number,
      readonly height: number,
    ) {}
  },
}));
vi.mock("@/lib/persist", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  loadModeDefaults: async () => {
    const { DEFAULT_MODE_DEFAULTS } = await import("@/lib/modeSettings");
    return { modeDefaults: { ...DEFAULT_MODE_DEFAULTS, flex: { ...DEFAULT_MODE_DEFAULTS.flex, ...settings } } };
  },
}));

import { FlexLinkWindow } from "./FlexLinkWindow";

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

describe("Flex window without adb (SPEC-45 §8)", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    vi.useFakeTimers();
    calls.length = 0;
    channels.length = 0;
    decoders.length = 0;
    Object.assign(win, { maximized: false, minimized: false, fullscreen: false, closed: 0, sizes: [] });
    follow = { action: "none" };
    settings = {};
    answers = {};
    place = { width: 960, height: 600 };
    dragHandler = null;
    reveal.mockClear();
    vi.stubGlobal("VideoDecoder", FakeDecoder);
    vi.stubGlobal("EncodedVideoChunk", class {});
    vi.stubGlobal(
      "ResizeObserver",
      class {
        constructor(heard: () => void) {
          resized = heard;
        }
        observe() {}
        disconnect() {}
      },
    );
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
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
      () => ({ x: 0, y: 0, left: 0, top: 0, ...place }) as DOMRect,
    );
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

  const settle = () => act(async () => void (await vi.advanceTimersByTimeAsync(0)));
  const render = async () => {
    await act(async () => root.render(<FlexLinkWindow deviceId="abc" name="Test Phone" />));
    await settle();
  };
  const say = async (message: unknown) => {
    await act(async () => channels[channels.length - 1].onmessage(message));
    await settle();
  };
  const state = (name: string, why: string | null = null) => say({ state: name, why });
  const live = async () => {
    await state("live");
    await state("live", "control");
  };
  const picture = async (width = 960, height = 600) => {
    await say(CONFIG);
    await say(KEY);
    await act(async () => decoders[decoders.length - 1].show(width, height));
  };
  const sent = (cmd: string) => calls.filter(([c]) => c === cmd).map(([, args]) => args);
  const inputs = () => sent("screen_input").map((a) => a.input as { kind: string; code?: number; down?: boolean });
  const button = (name: string) =>
    [...container.querySelectorAll("button")].find(
      (b) => b.getAttribute("aria-label") === name || b.textContent === name,
    );
  const press = async (name: string) => {
    expect(button(name), name).toBeTruthy();
    await act(async () => button(name)!.click());
    await settle();
  };
  const shortcut = async (code: string) => {
    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { code: "ControlRight" }));
      window.dispatchEvent(new KeyboardEvent("keydown", { code }));
      window.dispatchEvent(new KeyboardEvent("keyup", { code: "ControlRight" }));
    });
    await settle();
  };
  const rest = (ms: number) => act(async () => void (await vi.advanceTimersByTimeAsync(ms)));

  it("asks for a display of the picture's place, with the Flex settings", async () => {
    settings = { maxSize: 0, videoBitRate: 8_000_000, maxFps: 60, flexHome: "phone" };
    await render();
    expect(sent("flex_link_start")).toEqual([
      {
        deviceId: "abc",
        want: expect.objectContaining({ width: 960, height: 600, home: "phone", codec: "h264" }),
        channel: channels[0],
      },
    ]);
    expect(win.fullscreen).toBe(false);
  });

  it("resizes the display once the window rests, and only when the size changed", async () => {
    settings = { maxSize: 0 };
    await render();
    await live();
    expect(inputs()).toEqual([]);
    place = { width: 1000, height: 600 };
    await act(async () => resized());
    await rest(100);
    place = { width: 1200, height: 800 };
    await act(async () => resized());
    await rest(149);
    expect(inputs()).toEqual([]);
    await rest(1);
    expect(inputs()).toEqual([{ kind: "resize", width: 1200, height: 800 }]);
    await act(async () => resized());
    await rest(150);
    expect(inputs()).toHaveLength(1);
  });

  it("keeps the display of a minimized window", async () => {
    await render();
    await live();
    win.minimized = true;
    place = { width: 100, height: 40 };
    await act(async () => resized());
    await rest(150);
    expect(inputs()).toEqual([]);
  });

  it("asks for the size the window took while the phone started", async () => {
    settings = { maxSize: 0 };
    await render();
    place = { width: 1200, height: 800 };
    await live();
    expect(inputs()).toEqual([{ kind: "resize", width: 1200, height: 800 }]);
  });

  it.each(["asking", "lost"])("keeps a resize made while %s for when the phone takes it", async (at) => {
    settings = { maxSize: 0 };
    await render();
    if (at === "lost") await live();
    await state(at);
    place = { width: 1200, height: 800 };
    await act(async () => resized());
    await rest(150);
    // Told at once, so that the next try asks for it.
    expect(inputs()).toEqual([{ kind: "resize", width: 1200, height: 800 }]);
    calls.length = 0;
    await live();
    expect(inputs()).toEqual([{ kind: "resize", width: 1200, height: 800 }]);
  });

  it("tells a size taken back while the link was lost", async () => {
    settings = { maxSize: 0 };
    await render();
    await live();
    await state("lost");
    place = { width: 1200, height: 800 };
    await act(async () => resized());
    await rest(150);
    place = { width: 960, height: 600 };
    await act(async () => resized());
    await rest(150);
    expect(inputs().map((i) => (i as { width?: number }).width)).toEqual([1200, 960]);
  });

  it("does not start again more than once in half a minute", async () => {
    await render();
    await live();
    await picture();
    follow = { action: "restart" };
    await rest(3000);
    expect(sent("flex_link_start")).toHaveLength(2);
    await live();
    await picture();
    await rest(24_000);
    expect(sent("flex_link_start")).toHaveLength(2);
    await rest(9_000);
    expect(sent("flex_link_start")).toHaveLength(3);
  });

  it("sends Back and volume as keys, and Home as the Flex display's own", async () => {
    await render();
    await live();
    await shortcut("KeyB");
    await shortcut("KeyH");
    await shortcut("ArrowUp");
    // Nothing of these reaches a Flex display.
    await shortcut("KeyP");
    await shortcut("KeyO");
    await shortcut("KeyS");
    await shortcut("KeyN");
    expect(inputs().filter((i) => i.kind === "key" && i.down).map((i) => i.code)).toEqual([4, 24]);
    // Screen off works on a Flex (the phone's own panel), panels do not.
    expect(inputs().filter((i) => i.kind === "screen" || i.kind === "panel")).toEqual([
      { kind: "screen", on: false },
    ]);
    expect(sent("flex_link_home")).toEqual([{ deviceId: "abc" }]);
    expect(button("Power")).toBeUndefined();
    expect(button("Recent apps")).toBeUndefined();
    expect(button("End call")).toBeUndefined();
    expect(button("Screenshot")).toBeTruthy();
    expect(button("Record screen")).toBeTruthy();
    expect(button("Scroll")).toBeTruthy();
  });

  it("turns the phone's own screen off and back from the bar, and starts dark when the setting says so", async () => {
    settings = { turnScreenOff: true };
    await render();
    expect(sent("flex_link_start")[0].want).toMatchObject({ screen_off: true });
    await live();
    const label = "Turn phone screen off (keep mirroring)";
    expect(button(label)).toBeTruthy();
    expect(button(label)!.getAttribute("aria-pressed")).toBe("true");
    await press(label);
    await press(label);
    expect(inputs().filter((i) => i.kind === "screen")).toEqual([
      { kind: "screen", on: true },
      { kind: "screen", on: false },
    ]);
    await state("ended", "Flex has ended.");
    await state("live");
    await live();
    expect(button(label)!.getAttribute("aria-pressed")).toBe("true");
  });

  it("starts a Flex with the screen off off by default", async () => {
    await render();
    expect(sent("flex_link_start")[0].want).toMatchObject({ screen_off: false });
    await live();
    expect(button("Turn phone screen off (keep mirroring)")!.getAttribute("aria-pressed")).toBe("false");
  });

  it("uses the Flex scroll settings for the wheel in this window", async () => {
    settings = {
      maxSize: 0,
      scroll: { style: "smooth", speed: 2, touchpadSpeed: 1, smooth: true, inertia: "off" },
    };
    await render();
    await live();
    await picture();
    const surface = container.querySelector<HTMLElement>('[aria-label="Control Test Phone"]')!;
    await act(async () => {
      surface.dispatchEvent(new WheelEvent("wheel", { bubbles: true, deltaY: 100, clientX: 10, clientY: 20 }));
      vi.advanceTimersByTime(16);
    });
    const wheel = inputs().find((i) => i.kind === "wheel") as { dx: number; dy: number } | undefined;
    expect(wheel).toMatchObject({ dx: 0, dy: -2 });
  });

  it("sends files dropped on the Flex window to the phone over the Companion", async () => {
    answers = {
      phone_link_can_send_files: true,
      phone_link_send_files: [{ id: 1, batch: 1, name: "a.txt", refused: null }],
    };
    await render();
    expect(dragHandler).toBeTruthy();
    await act(async () => {
      dragHandler!({ payload: { type: "drop", paths: ["C:\\a.txt"] } });
    });
    await settle();
    expect(sent("phone_link_send_files")).toEqual([
      { serial: "companion-abc", paths: ["C:\\a.txt"] },
    ]);
    expect(container.textContent).toContain("Sending 1 file to the phone.");
  });

  it("takes a screenshot of the Flex picture and shows it in its folder", async () => {
    answers = {
      save_frame_screenshot: { savedPath: "C:/Shots/Screenshot_abc.png", fallbackFrom: null },
    };
    await render();
    await live();
    await picture();
    await press("Screenshot");
    const shot = sent("save_frame_screenshot")[0];
    expect(shot).toBeInstanceOf(Uint8Array);
    expect(container.textContent).toContain("Screenshot saved");
    const show = [...container.querySelectorAll("button")].find(
      (b) => b.textContent === "Show in folder",
    )!;
    await act(async () => show.click());
    expect(reveal).toHaveBeenCalledWith("C:/Shots/Screenshot_abc.png");
  });

  it("goes to full screen and back by Right Ctrl + F", async () => {
    await render();
    await live();
    await shortcut("KeyF");
    expect(win.fullscreen).toBe(true);
    expect(container.textContent).not.toContain("AnyLeap Flex");
    await shortcut("KeyF");
    expect(win.fullscreen).toBe(false);
    await shortcut("KeyF");
    // A Flex that ended gives the buttons back, and Maximize leaves full screen.
    await state("ended", "Flex has ended.");
    expect(button("Ask again")).toBeTruthy();
    await press("Maximize");
    expect(win.fullscreen).toBe(false);
    expect(win.maximized).toBe(false);
  });

  it("starts in full screen when the settings say so", async () => {
    settings = { fullscreen: true };
    await render();
    expect(win.fullscreen).toBe(true);
  });

  it("gives the window the settings' fixed size once", async () => {
    settings = { flexDisplaySize: "800x500/160" };
    await render();
    expect(win.sizes).toHaveLength(1);
    await state("ended", "no");
    await press("Ask again");
    expect(win.sizes).toHaveLength(1);
  });

  it("swaps the window's sides for a turn by hand and tells the follow", async () => {
    await render();
    await live();
    await picture();
    await shortcut("KeyR");
    expect(sent("flex_link_turned")).toEqual([{ deviceId: "abc", picture: [960, 600] }]);
    expect(win.sizes).toHaveLength(1);
    const [width, height] = win.sizes[0];
    expect(height).toBeGreaterThan(width - (window.innerWidth - 960));
  });

  it("does what the look at a turned display says", async () => {
    settings = { maxSize: 0 };
    await render();
    await live();
    await picture();
    follow = { action: "swap", width: 600, height: 960 };
    await rest(3000);
    expect(sent("flex_link_follow")).toEqual([{ deviceId: "abc", picture: [960, 600], area: [960, 600] }]);
    expect(win.sizes).toHaveLength(1);
    follow = { action: "resize" };
    await rest(3000);
    expect(inputs().filter((i) => i.kind === "resize")).toEqual([{ kind: "resize", width: 960, height: 600 }]);
    follow = { action: "restart" };
    await rest(3000);
    expect(sent("flex_link_start")).toHaveLength(2);
  });

  it("lets go of what is held when the display changes its size", async () => {
    await render();
    await live();
    await picture();
    await act(async () => decoders[0].show(960, 600));
    expect(inputs().filter((i) => i.kind === "lift")).toHaveLength(0);
    await act(async () => decoders[0].show(1200, 800));
    await settle();
    expect(inputs().filter((i) => i.kind === "lift")).toHaveLength(1);
    // And that did not start the session again.
    expect(sent("flex_link_start")).toHaveLength(1);
  });

  it("stops on request, asks again when told to, and closes its own window", async () => {
    await render();
    await live();
    await press("Stop");
    expect(sent("screen_stop")).toEqual([{ deviceId: "abc" }]);
    expect(container.textContent).toContain("Stopped.");
    await act(async () => win.askAgain());
    await settle();
    expect(sent("flex_link_start")).toHaveLength(2);
    await press("Close");
    expect(win.closed).toBe(1);
  });

  const maps = { task: 7, package: "com.example.maps", front: true };
  const bar = () => container.querySelector('[aria-label="Flex taskbar"]');
  const panel = () => container.querySelector('[aria-label="Phone load"]');
  const meter = () =>
    [...container.querySelectorAll("button")].find((b) =>
      b.getAttribute("aria-label")?.startsWith("Phone load:"),
    )!;

  it("lists, switches, closes and goes home by this window's session (SPEC-45 §4.6)", async () => {
    const apps = [{ package: "com.example.maps", label: "Maps" }];
    answers = { flex_list_tasks: [maps], flex_close_task: [], flex_all_apps: "openPhoneApps", phone_list_apps: apps };
    await render();
    // Nothing to ask before the Flex takes input.
    expect(bar()).toBeNull();
    expect(sent("flex_list_tasks")).toEqual([]);
    await live();
    expect(bar()).toBeTruthy();
    const sessionId = "flexlink-abc";
    expect(sent("flex_list_tasks")).toContainEqual({ sessionId });
    await press("Maps");
    expect(sent("flex_switch_task")).toEqual([{ sessionId, task: 7 }]);
    // The control bar has a Home of its own, by another way.
    await act(async () => bar()!.querySelector<HTMLButtonElement>('[aria-label="Home"]')!.click());
    await settle();
    expect(sent("flex_go_home")).toEqual([{ sessionId }]);
    await press("All apps");
    expect(sent("flex_all_apps")).toEqual([{ sessionId }]);
    await press("Close Maps");
    expect(sent("flex_close_task")).toEqual([{ sessionId, task: 7 }]);
  });

  it("keeps the taskbar in full screen, as the window over adb does", async () => {
    await render();
    await live();
    await shortcut("KeyF");
    expect(win.fullscreen).toBe(true);
    expect(bar()).toBeTruthy();
  });

  it("has no taskbar and reads nothing when Show taskbar is off", async () => {
    settings = { showTaskbar: false };
    await render();
    await live();
    await rest(5000);
    expect(bar()).toBeNull();
    expect(sent("flex_list_tasks")).toEqual([]);
    expect(sent("flex_load_sample")).toEqual([]);
  });

  it("keeps the load panel open for an Escape typed to the phone", async () => {
    await render();
    await live();
    await act(async () => meter().click());
    await settle();
    expect(sent("set_flex_load_panel_open")).toEqual([
      expect.objectContaining({ windowLabel: "flexlink-abc", open: true }),
    ]);
    expect(panel()).toBeTruthy();
    const field = container.querySelector("textarea")!;
    await act(async () => {
      field.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape", bubbles: true }));
    });
    await settle();
    expect(panel()).toBeTruthy();
    expect(inputs().some((i) => i.kind === "key" && i.down)).toBe(true);
  });

  it("asks the phone for nothing while the window is minimized", async () => {
    await render();
    await live();
    win.minimized = true;
    await rest(2000);
    calls.length = 0;
    await rest(12_000);
    expect(sent("flex_list_tasks")).toEqual([]);
    expect(sent("flex_load_sample")).toEqual([]);
  });

  it("shows why a start was refused", async () => {
    await render();
    await state("ended", "Another computer uses Flex on this phone. Stop it there, then ask again.");
    expect(container.textContent).toContain("Another computer uses Flex");
    expect(button("Stop")).toBeUndefined();
  });
});
