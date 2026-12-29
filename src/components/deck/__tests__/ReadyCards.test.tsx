import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ReadyCards } from "../ReadyCards";
import { screenOpen } from "@/lib/tauri";
import type { FlexSupport } from "@/types/phone";

const mockFlex = vi.fn<(serial: string) => Promise<FlexSupport | null>>();
let flexHome: ((e: { payload: { sessionId: string; state: string } }) => void) | null = null;

vi.mock("@/services/phoneHubService", () => ({
  phoneFlexSupport: (serial: string) => mockFlex(serial),
}));
vi.mock("@/lib/tauri", () => ({
  screenOpen: vi.fn(async () => {}),
  onFlexHomeState: vi.fn(async (cb: typeof flexHome) => {
    flexHome = cb;
    return () => {};
  }),
}));
vi.mock("@/components/phone/useAudioOnly", () => ({
  useAudioOnly: () => ({ playing: false, busy: false, toggle: vi.fn() }),
  usePhoneSound: () => ({ active: false, state: "idle", why: null, busy: false, toggle: vi.fn() }),
}));
const mockPcSound = {
  active: false,
  state: "idle",
  pcSpeakers: "unmuted",
  why: null as string | null,
  alsoPlayOnPc: false,
  setAlsoPlayOnPc: vi.fn(),
  busy: false,
  toggle: vi.fn(),
};

vi.mock("@/components/phone/usePcSound", () => ({
  usePcSound: () => mockPcSound,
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
