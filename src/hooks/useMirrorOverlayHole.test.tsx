import { act, useRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { mockSetHole } = vi.hoisted(() => ({
  mockSetHole: vi.fn(async () => {}),
}));

vi.mock("@/lib/tauri", () => ({
  setMirrorOverlayHole: mockSetHole,
  getScrollMultiplier: vi.fn(async () => 1.5),
  setScrollFeel: vi.fn(async () => null),
  showMainWindow: vi.fn(async () => {}),
}));

vi.mock("@/lib/persist", async (orig) => ({
  ...(await orig<typeof import("@/lib/persist")>()),
  saveModeDefaults: vi.fn(async () => {}),
}));

vi.mock("@tauri-apps/api/event", () => ({
  emit: vi.fn(async () => {}),
  listen: vi.fn(async () => () => {}),
}));

import { useMirrorOverlayHole } from "./useMirrorOverlayHole";
import { ScrollPopover } from "@/components/ScrollPopover";
import { MorePopover } from "@/components/MorePopover";
import { defaultModeDefaults } from "@/lib/modeSettings";
import { useAppStore } from "@/store/useAppStore";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function Harness({ open }: { open: boolean }) {
  const ref = useRef<HTMLDivElement>(null);
  useMirrorOverlayHole(ref, open);
  return open ? <div ref={ref} data-testid="panel" /> : null;
}

describe("useMirrorOverlayHole", () => {
  let host: HTMLDivElement;
  let root: Root;
  let resizeCallbacks: Array<() => void> = [];
  let currentRect = { left: 100.4, top: 200.2, width: 296, height: 240 };

  beforeEach(() => {
    mockSetHole.mockClear();
    resizeCallbacks = [];
    currentRect = { left: 100.4, top: 200.2, width: 296, height: 240 };

    Object.defineProperty(window, "devicePixelRatio", {
      configurable: true,
      value: 1.5,
    });

    vi.stubGlobal(
      "ResizeObserver",
      class ResizeObserver {
        constructor(cb: () => void) {
          resizeCallbacks.push(cb);
        }
        observe() {}
        disconnect() {}
        unobserve() {}
      },
    );

    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
      () =>
        ({
          x: currentRect.left,
          y: currentRect.top,
          left: currentRect.left,
          top: currentRect.top,
          width: currentRect.width,
          height: currentRect.height,
          right: currentRect.left + currentRect.width,
          bottom: currentRect.top + currentRect.height,
          toJSON: () => ({}),
        }) as DOMRect,
    );

    useAppStore.setState({ modeDefaults: defaultModeDefaults() });
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    host.remove();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("sends physical-pixel rect on open, updates on resize, and sends null on close", () => {
    act(() => root.render(<Harness open={false} />));
    expect(mockSetHole).not.toHaveBeenCalled();

    act(() => root.render(<Harness open={true} />));
    // 100.4 * 1.5 = 150.6 -> floor 150; 200.2 * 1.5 = 300.3 -> floor 300
    // (100.4 + 296) * 1.5 = 594.6 -> ceil 595 (width 445); (200.2 + 240) * 1.5 = 660.3 -> ceil 661 (height 361)
    expect(mockSetHole).toHaveBeenCalledTimes(1);
    expect(mockSetHole).toHaveBeenLastCalledWith({
      x: 150,
      y: 300,
      width: 445,
      height: 361,
    });

    currentRect = { left: 100, top: 180, width: 296, height: 280 };
    act(() => {
      for (const cb of resizeCallbacks) cb();
    });
    expect(mockSetHole).toHaveBeenLastCalledWith({
      x: 150,
      y: 270,
      width: 444,
      height: 420,
    });

    act(() => root.render(<Harness open={false} />));
    expect(mockSetHole).toHaveBeenLastCalledWith(null);
  });

  it("sends null on unmount while open", () => {
    act(() => root.render(<Harness open={true} />));
    expect(mockSetHole).toHaveBeenCalledWith({
      x: 150,
      y: 300,
      width: 445,
      height: 361,
    });

    act(() => root.unmount());
    expect(mockSetHole).toHaveBeenLastCalledWith(null);
  });

  it("wires ScrollPopover and MorePopover open/close to setMirrorOverlayHole", async () => {
    await act(async () => {
      root.render(
        <div>
          <ScrollPopover serial="DEV1" mode="mirror" />
          <MorePopover
            items={[{ id: "dnd", label: "Do Not Disturb", kind: "toggle", pressed: false }]}
            icons={{}}
            onActivate={() => {}}
          />
        </div>,
      );
    });
    expect(mockSetHole).not.toHaveBeenCalled();

    const scrollBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Scroll"]')!;
    await act(async () => scrollBtn.click());
    expect(mockSetHole).toHaveBeenCalledWith({
      x: 150,
      y: 300,
      width: 445,
      height: 361,
    });

    await act(async () => {
      document.activeElement?.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }),
      );
    });
    expect(mockSetHole).toHaveBeenLastCalledWith(null);

    mockSetHole.mockClear();
    const moreBtn = host.querySelector<HTMLButtonElement>('button[aria-label="More"]')!;
    await act(async () => moreBtn.click());
    expect(mockSetHole).toHaveBeenCalledWith({
      x: 150,
      y: 300,
      width: 445,
      height: 361,
    });

    await act(async () => {
      document.activeElement?.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }),
      );
    });
    expect(mockSetHole).toHaveBeenLastCalledWith(null);
  });
});
