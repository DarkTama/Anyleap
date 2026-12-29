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
}));

describe("ReadyCards Flex support", () => {
  let root: Root;
  let box: HTMLDivElement;
  const onStart = vi.fn();

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    mockFlex.mockReset();
    onStart.mockReset();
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
    expect(box.textContent).toContain("No sound and no recording this way.");
    expect(button("Mirror settings")).toBeNull();
    act(() => button("Start Mirror")!.click());
    expect(screenOpen).toHaveBeenCalledWith("abc");
    expect(onStart).not.toHaveBeenCalled();
  });
});
