import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

type Channel = { onmessage: (m: unknown) => void };
const calls: Array<[string, Record<string, unknown>]> = [];
const channels: Channel[] = [];
const win = { maximized: false, sizes: [] as Array<[number, number]> };
const decoders: FakeDecoder[] = [];

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string, args: Record<string, unknown>) => {
    calls.push([cmd, args]);
    if (cmd === "screen_start") channels.push(args.channel as Channel);
  }),
  Channel: class {
    onmessage = () => {};
  },
}));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    isMaximized: async () => win.maximized,
    setSize: async (s: { width: number; height: number }) => void win.sizes.push([s.width, s.height]),
  }),
  LogicalSize: class {
    constructor(
      readonly width: number,
      readonly height: number,
    ) {}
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
    channels.length = 0;
    decoders.length = 0;
    win.maximized = false;
    win.sizes = [];
    vi.stubGlobal("VideoDecoder", FakeDecoder);
    vi.stubGlobal("EncodedVideoChunk", class {});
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
  };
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

  it("asks the phone when it opens and says what to do there", async () => {
    await render();
    expect(calls).toEqual([["screen_start", { deviceId: "abc", channel: channels[0] }]]);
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
    expect(calls.map((c) => c[0])).toEqual(["screen_start", "screen_start"]);
    expect(channels).toHaveLength(2);
    expect(text()).not.toContain("declined");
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

  it("says when this PC cannot show the video, and asks the phone nothing", async () => {
    vi.stubGlobal("VideoDecoder", undefined);
    await render();
    expect(text()).toContain("This PC cannot show the video.");
    expect(calls).toEqual([]);
  });
});
