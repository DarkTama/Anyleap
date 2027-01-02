import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ReadyCards } from "../ReadyCards";
import { getSarStatus, screenOpen } from "@/lib/tauri";
import type { FlexSupport } from "@/types/phone";

const mockFlex = vi.fn<(serial: string) => Promise<FlexSupport | null>>();
let flexHome: ((e: { payload: { sessionId: string; state: string } }) => void) | null = null;
type LevelEvent = { deviceId: string; kind: "mic" | "sound"; level: number };
const levelListeners = vi.hoisted(() => [] as Array<(e: LevelEvent) => void>);

vi.mock("@/services/phoneHubService", () => ({
  phoneFlexSupport: (serial: string) => mockFlex(serial),
}));
vi.mock("@/lib/tauri", () => ({
  screenOpen: vi.fn(async () => {}),
  getSarStatus: vi.fn(async () => ({ installed: false, accessible: false })),
  onFlexHomeState: vi.fn(async (cb: typeof flexHome) => {
    flexHome = cb;
    return () => {};
  }),
  onPhoneAudioLevel: vi.fn(async (cb: (e: LevelEvent) => void) => {
    levelListeners.push(cb);
    return () => {};
  }),
}));
const mockPhoneSound = {
  active: false,
  state: "idle",
  why: null as string | null,
  busy: false,
  toggle: vi.fn(),
};

vi.mock("@/components/phone/useAudioOnly", () => ({
  useAudioOnly: () => ({ playing: false, busy: false, toggle: vi.fn() }),
  usePhoneSound: () => mockPhoneSound,
}));
const mockPcSound = {
  active: false,
  state: "idle",
  pcSpeakers: "unmuted",
  why: null as string | null,
  alsoPlayOnPc: false,
  setAlsoPlayOnPc: vi.fn(),
  mode: "all_pc" as "virtual" | "all_pc",
  setMode: vi.fn(),
  busy: false,
  toggle: vi.fn(),
};

vi.mock("@/components/phone/usePcSound", () => ({
  usePcSound: () => mockPcSound,
}));

const mockMic = {
  active: false,
  state: "idle",
  why: null as string | null,
  busy: false,
  outputs: [] as { id: string; name: string; isDefault: boolean }[],
  selectedOutput: "",
  setSelectedOutput: vi.fn(),
  toggle: vi.fn(),
};

vi.mock("@/components/phone/usePhoneMic", () => ({
  usePhoneMic: () => mockMic,
}));

describe("ReadyCards Flex support", () => {
  let root: Root;
  let box: HTMLDivElement;
  const onStart = vi.fn();

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    mockFlex.mockReset();
    onStart.mockReset();
    mockPcSound.active = false;
    mockPcSound.state = "idle";
    mockPcSound.pcSpeakers = "unmuted";
    mockPcSound.why = null;
    box = document.createElement("div");
    document.body.appendChild(box);
    root = createRoot(box);
  });
  afterEach(() => {
    act(() => root.unmount());
    box.remove();
  });

  const show = async () => {
    await act(async () => {
      root.render(
        <ReadyCards
          offers={{ adb: true, ready: [{ id: "flex", state: "ready" }], missing: [] } as never}
          running={[]}
          adbSerial="USB1"
          openPanel={null}
          busy={false}
          onStart={onStart}
          onStop={vi.fn()}
          onPanel={vi.fn()}
        />,
      );
    });
  };
  const button = (name: string) => box.querySelector<HTMLButtonElement>(`button[aria-label="${name}"]`);

  it.each(["works", null] as const)("changes nothing for %s", async (flex) => {
    mockFlex.mockResolvedValue(flex);
    await show();
    expect(button("Start Flex")).not.toBeNull();
    expect(box.textContent).not.toContain("second screen");
    expect(box.textContent).not.toContain("Not tried yet");
  });

  it("says quietly that an untried phone should work", async () => {
    mockFlex.mockResolvedValue("supported");
    await show();
    expect(box.textContent).toContain("Should work on this phone. Not tried yet.");
    expect(button("Start Flex")).not.toBeNull();
  });

  it("says why it will not work and still starts Flex", async () => {
    mockFlex.mockResolvedValue("unsupported");
    await show();
    expect(box.textContent).toContain(
      "This phone does not allow apps on a second screen, which Flex needs.",
    );
    act(() => button("Try anyway")!.click());
    expect(onStart).toHaveBeenCalledWith("flex");
  });

  it("asks again when a start reached AnyFlex", async () => {
    mockFlex.mockResolvedValueOnce("supported").mockResolvedValue("works");
    await show();
    await act(async () => flexHome!({ payload: { sessionId: "s", state: "ready" } }));
    expect(box.textContent).not.toContain("Not tried yet");
  });

  it("opens the screen window for Mirror without debugging, and names what it does not have", async () => {
    mockFlex.mockResolvedValue(null);
    await act(async () => {
      root.render(
        <ReadyCards
          offers={{ adb: false, ready: [{ id: "mirror", state: "start", link: true }], missing: null } as never}
          running={[]}
          adbSerial={null}
          companionId="abc"
          openPanel={null}
          busy={false}
          onStart={onStart}
          onStop={vi.fn()}
          onPanel={vi.fn()}
        />,
      );
    });
    expect(box.textContent).toContain("No recording this way.");
    expect(box.textContent).not.toContain("No sound and no recording this way.");
    expect(button("Mirror settings")).toBeNull();
    act(() => button("Start Mirror")!.click());
    expect(screenOpen).toHaveBeenCalledWith("abc", true);
    expect(onStart).not.toHaveBeenCalled();
  });
});

describe("ReadyCards PC sound notices", () => {
  let root: Root;
  let box: HTMLDivElement;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    vi.mocked(getSarStatus).mockResolvedValue({ installed: false, accessible: false });
    mockPcSound.mode = "all_pc";
    mockPcSound.alsoPlayOnPc = false;
    box = document.createElement("div");
    document.body.appendChild(box);
    root = createRoot(box);
  });
  afterEach(() => {
    act(() => root.unmount());
    box.remove();
  });

  const showPcSound = async (why: string | null) => {
    mockPcSound.state = "ended";
    mockPcSound.why = why;
    await act(async () => {
      root.render(
        <ReadyCards
          offers={{ adb: false, ready: [{ id: "pcSound", state: "ready" }], missing: [] } as never}
          running={[]}
          adbSerial={null}
          openPanel={null}
          busy={false}
          onStart={vi.fn()}
          onStop={vi.fn()}
          onPanel={vi.fn()}
        />,
      );
    });
  };

  it("renders normal phone stop as a muted note, not a warning", async () => {
    await showPcSound("Stopped on the phone.");
    const note = Array.from(box.querySelectorAll("p")).find((p) =>
      p.textContent?.includes("Stopped on the phone."),
    );
    expect(note).not.toBeUndefined();
    expect(note!.className).not.toContain("text-status-warning");
  });

  it("notes that PC speakers play slightly ahead of the phone", async () => {
    await showPcSound(null);
    expect(box.textContent).toContain("PC speakers play slightly ahead of the phone over Wi-Fi.");
  });

  it("keeps text-status-warning for error reasons", async () => {
    await showPcSound("The connection to the phone was lost.");
    const warn = Array.from(box.querySelectorAll("p")).find((p) =>
      p.textContent?.includes("connection to the phone was lost"),
    );
    expect(warn).not.toBeUndefined();
    expect(warn!.className).toContain("text-status-warning");
  });
});

describe("ReadyCards Android sound notes and phone microphone", () => {
  let root: Root;
  let box: HTMLDivElement;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    mockMic.active = false;
    mockMic.state = "idle";
    mockMic.why = null;
    mockMic.busy = false;
    mockMic.outputs = [];
    mockMic.selectedOutput = "";
    mockMic.toggle.mockReset();
    mockMic.setSelectedOutput.mockReset();
    box = document.createElement("div");
    document.body.appendChild(box);
    root = createRoot(box);
  });
  afterEach(() => {
    act(() => root.unmount());
    box.remove();
  });

  const show = async (
    ready: { id: string; state: string }[],
    androidVersion: string | null = null,
    adb = false,
  ) => {
    await act(async () => {
      root.render(
        <ReadyCards
          offers={{ adb, ready, missing: adb ? null : "debugging" } as never}
          running={[]}
          adbSerial={adb ? "USB1" : null}
          companionId="abc"
          androidVersion={androidVersion}
          openPanel={null}
          busy={false}
          onStart={vi.fn()}
          onStop={vi.fn()}
          onPanel={vi.fn()}
        />,
      );
    });
  };
  const button = (name: string) => box.querySelector<HTMLButtonElement>(`button[aria-label="${name}"]`);

  it.each([
    ["10", "Sound needs Android 11 or newer. The picture still comes."],
    ["11", "Android 11 needs the phone unlocked when sound starts."],
  ])("shows the Android %s note on Audio only for a Companion-only phone", async (version, note) => {
    await show([{ id: "audio", state: "start" }], version);
    expect(box.textContent).toContain(note);
  });

  it("shows no Android note on 12 and newer, or over adb", async () => {
    await show([{ id: "audio", state: "start" }], "12");
    expect(box.textContent).not.toContain("Sound needs Android 11 or newer.");
    expect(box.textContent).not.toContain("Android 11 needs the phone unlocked");
    await show([{ id: "audio", state: "start" }], "10", true);
    expect(box.textContent).not.toContain("Sound needs Android 11 or newer.");
  });

  it("starts and stops the phone microphone and shows its progress", async () => {
    await show([{ id: "mic", state: "start" }], "16");
    expect(box.textContent).toContain("Phone microphone");
    expect(box.textContent).toContain("Use the phone's microphone on this PC.");
    const start = button("Start phone microphone");
    expect(start).not.toBeNull();
    act(() => start!.click());
    expect(mockMic.toggle).toHaveBeenCalledTimes(1);

    mockMic.active = true;
    mockMic.state = "asking";
    await show([{ id: "mic", state: "start" }], "16");
    expect(box.textContent).toContain("Waiting for Allow on the phone.");
    expect(box.textContent).toContain("Stop to change the output.");
    const stop = button("Stop phone microphone");
    expect(stop).not.toBeNull();
    act(() => stop!.click());
    expect(mockMic.toggle).toHaveBeenCalledTimes(2);

    mockMic.state = "lost";
    await show([{ id: "mic", state: "start" }], "16");
    expect(box.textContent).toContain("Connection lost. Reconnecting...");

    mockMic.active = false;
    mockMic.state = "ended";
    mockMic.why = "Stopped on the phone.";
    await show([{ id: "mic", state: "start" }], "16");
    expect(box.textContent).toContain("Stopped on the phone.");
    expect(button("Start phone microphone")).not.toBeNull();
  });

  it("lists the render outputs and keeps the selection while live", async () => {
    mockMic.outputs = [
      { id: "speakers", name: "Speakers", isDefault: true },
      { id: "cable", name: "Cable Input", isDefault: false },
    ];
    mockMic.selectedOutput = "cable";
    await show([{ id: "mic", state: "start" }], "16");
    const select = box.querySelector<HTMLSelectElement>('select[aria-label="Phone microphone output"]');
    expect(select).not.toBeNull();
    expect(select!.disabled).toBe(false);
    expect(Array.from(select!.options).map((o) => o.textContent)).toEqual([
      "Default output",
      "Speakers (default)",
      "Cable Input",
    ]);
    expect(select!.value).toBe("cable");
    act(() => {
      select!.value = "";
      select!.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(mockMic.setSelectedOutput).toHaveBeenCalledWith("");

    mockMic.active = true;
    mockMic.state = "live";
    await show([{ id: "mic", state: "start" }], "16");
    expect(
      box.querySelector<HTMLSelectElement>('select[aria-label="Phone microphone output"]')!.disabled,
    ).toBe(true);
  });
});

describe("ReadyCards PC sound output device (SPEC-49)", () => {
  let root: Root;
  let box: HTMLDivElement;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    mockPcSound.active = false;
    mockPcSound.state = "idle";
    mockPcSound.why = null;
    mockPcSound.alsoPlayOnPc = false;
    mockPcSound.mode = "virtual";
    box = document.createElement("div");
    document.body.appendChild(box);
    root = createRoot(box);
  });
  afterEach(() => {
    act(() => root.unmount());
    box.remove();
  });

  const showPcSound = async () => {
    await act(async () => {
      root.render(
        <ReadyCards
          offers={{ adb: false, ready: [{ id: "pcSound", state: "ready" }], missing: [] } as never}
          running={[]}
          adbSerial={null}
          companionId="abc"
          phoneName="Pixel 9"
          openPanel={null}
          busy={false}
          onStart={vi.fn()}
          onStop={vi.fn()}
          onPanel={vi.fn()}
        />,
      );
      await Promise.resolve();
    });
  };

  it("offers Output device and All PC sound and names the phone when SAR is present", async () => {
    vi.mocked(getSarStatus).mockResolvedValue({ installed: true, accessible: true });
    await showPcSound();
    const select = box.querySelector<HTMLSelectElement>('select[aria-label="PC sound output mode"]');
    expect(select).not.toBeNull();
    expect(Array.from(select!.options).map((o) => o.textContent)).toEqual([
      "Output device",
      "All PC sound",
    ]);
    expect(select!.value).toBe("virtual");
    expect(box.textContent).toContain(
      "Pick Pixel 9 in Windows Sound or Volume Mixer to send specific apps to this phone.",
    );
    expect(box.textContent).not.toContain("Synchronous Audio Router");
  });

  it("notes the synced 110 ms local playback when Also play on this PC is on", async () => {
    vi.mocked(getSarStatus).mockResolvedValue({ installed: true, accessible: true });
    mockPcSound.alsoPlayOnPc = true;
    await showPcSound();
    expect(box.textContent).toContain("about 110 ms later to stay in sync");
    expect(box.textContent).not.toContain("PC speakers play slightly ahead");
  });

  it("keeps the ahead note in All PC sound mode", async () => {
    vi.mocked(getSarStatus).mockResolvedValue({ installed: true, accessible: true });
    mockPcSound.mode = "all_pc";
    await showPcSound();
    expect(box.textContent).toContain("PC speakers play slightly ahead of the phone over Wi-Fi.");
    expect(box.textContent).not.toContain("about 110 ms later");
  });

  it("keeps the current behavior and notes the optional driver when SAR is absent", async () => {
    vi.mocked(getSarStatus).mockResolvedValue({ installed: false, accessible: false });
    await showPcSound();
    expect(box.querySelector('select[aria-label="PC sound output mode"]')).toBeNull();
    expect(box.textContent).toContain(
      "Installing the optional Synchronous Audio Router driver enables a dedicated Windows output device.",
    );
    expect(box.textContent).toContain("PC speakers play slightly ahead of the phone over Wi-Fi.");
  });

  it("says the output device could not be reached when installed but inaccessible", async () => {
    vi.mocked(getSarStatus).mockResolvedValue({ installed: true, accessible: false });
    await showPcSound();
    expect(box.querySelector('select[aria-label="PC sound output mode"]')).toBeNull();
    expect(box.textContent).toContain("The Windows output device could not be reached.");
  });
});

describe("ReadyCards audio level meters", () => {
  let root: Root;
  let box: HTMLDivElement;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    levelListeners.length = 0;
    mockMic.active = false;
    mockMic.state = "idle";
    mockMic.why = null;
    mockMic.busy = false;
    mockMic.outputs = [];
    mockMic.selectedOutput = "";
    mockPhoneSound.active = false;
    mockPhoneSound.state = "idle";
    mockPhoneSound.why = null;
    mockPhoneSound.busy = false;
    box = document.createElement("div");
    document.body.appendChild(box);
    root = createRoot(box);
  });
  afterEach(() => {
    act(() => root.unmount());
    box.remove();
  });

  const show = async (ready: { id: string; state: string }[]) => {
    await act(async () => {
      root.render(
        <ReadyCards
          offers={{ adb: false, ready, missing: null } as never}
          running={[]}
          adbSerial={null}
          companionId="abc"
          openPanel={null}
          busy={false}
          onStart={vi.fn()}
          onStop={vi.fn()}
          onPanel={vi.fn()}
        />,
      );
      await Promise.resolve();
    });
  };
  const emitLevel = (e: LevelEvent) => {
    act(() => {
      for (const listener of [...levelListeners]) listener(e);
    });
  };
  const meter = () => box.querySelector<HTMLElement>('[role="meter"]');
  const bars = () => Array.from(box.querySelectorAll<HTMLDivElement>("[data-level]"));

  it("shows the microphone meter only while live and updates from live events", async () => {
    mockMic.active = true;
    mockMic.state = "asking";
    await show([{ id: "mic", state: "start" }]);
    expect(meter()).toBeNull();

    mockMic.state = "live";
    await show([{ id: "mic", state: "start" }]);
    expect(meter()).not.toBeNull();
    expect(bars()).toHaveLength(20);

    emitLevel({ deviceId: "abc", kind: "mic", level: 42 });
    expect(bars()[19].dataset.level).toBe("42");
    expect(box.textContent).toContain("Signal");

    emitLevel({ deviceId: "other", kind: "mic", level: 99 });
    emitLevel({ deviceId: "abc", kind: "sound", level: 99 });
    expect(bars()[19].dataset.level).toBe("42");

    emitLevel({ deviceId: "abc", kind: "mic", level: 93 });
    expect(bars()[19].dataset.level).toBe("93");
    expect(bars()[19].className).toContain("bg-status-danger");
    expect(box.textContent).toContain("Clipping");

    mockMic.active = false;
    mockMic.state = "ended";
    await show([{ id: "mic", state: "start" }]);
    expect(meter()).toBeNull();

    mockMic.active = true;
    mockMic.state = "live";
    await show([{ id: "mic", state: "start" }]);
    expect(bars()[19].dataset.level).toBe("0");
    expect(box.textContent).toContain("Quiet");
  });

  it("shows the Audio only meter whenever Phone Sound is live", async () => {
    mockPhoneSound.active = true;
    mockPhoneSound.state = "asking";
    await show([{ id: "audio", state: "start" }]);
    expect(meter()).toBeNull();

    mockPhoneSound.state = "live";
    await show([{ id: "audio", state: "start" }]);
    expect(meter()).not.toBeNull();

    emitLevel({ deviceId: "abc", kind: "sound", level: 67 });
    expect(bars()[19].dataset.level).toBe("67");
    expect(bars()[19].className).toContain("bg-gold-400");
    emitLevel({ deviceId: "abc", kind: "mic", level: 95 });
    emitLevel({ deviceId: "zzz", kind: "sound", level: 95 });
    expect(bars()[19].dataset.level).toBe("67");

    mockPhoneSound.active = false;
    mockPhoneSound.state = "ended";
    await show([{ id: "audio", state: "start" }]);
    expect(meter()).toBeNull();
  });
});
