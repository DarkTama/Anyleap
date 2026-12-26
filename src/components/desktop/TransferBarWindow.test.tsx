import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TransferBarWindow } from "./TransferBarWindow";
import * as kvmService from "@/services/kvmService";
import {
  TRANSFER_CANCEL_FALLBACK_MS,
  type TransferBarState,
} from "./transferBarReducer";

const mockSetSize = vi.fn(() => Promise.resolve());
const mockSetPosition = vi.fn(() => Promise.resolve());
const mockClose = vi.fn(() => Promise.resolve());

vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: () => ({
    setSize: mockSetSize,
    setPosition: mockSetPosition,
    close: mockClose,
  }),
}));

vi.mock("@tauri-apps/api/dpi", () => ({
  LogicalSize: class LogicalSize {
    width: number;
    height: number;
    constructor(width: number, height: number) {
      this.width = width;
      this.height = height;
    }
  },
  LogicalPosition: class LogicalPosition {
    x: number;
    y: number;
    constructor(x: number, y: number) {
      this.x = x;
      this.y = y;
    }
  },
}));

const mockRevealItemInDir = vi.fn(() => Promise.resolve());
vi.mock("@tauri-apps/plugin-opener", () => ({
  revealItemInDir: (...args: unknown[]) => mockRevealItemInDir(...(args as [])),
}));

let sendBar: (bar: TransferBarState) => void = () => {};
let firstBar: TransferBarState = { transfers: [], notice: null };
vi.mock("@/services/kvmService", () => ({
  kvmCancelTransfer: vi.fn(() => Promise.resolve()),
  kvmFetchClip: vi.fn(() => Promise.resolve()),
  listenOverlayBar: vi.fn((cb: (bar: TransferBarState) => void) => {
    sendBar = cb;
    return Promise.resolve(() => {});
  }),
  overlayBarState: vi.fn(() => Promise.resolve(firstBar)),
  overlayBarDismissNotice: vi.fn(() => Promise.resolve()),
  overlayBarDismissTransfer: vi.fn(() => Promise.resolve()),
}));

async function show(bar: TransferBarState, root: Root) {
  firstBar = bar;
  await act(async () => {
    root.render(<TransferBarWindow />);
  });
}

describe("TransferBarWindow hit area & sizing (SPEC-25)", () => {
  let container: HTMLDivElement;
  let root: Root;
  let resizeCallbacks: Array<() => void> = [];
  let mockRect = { width: 220.4, height: 32.2 };

  beforeEach(() => {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    mockSetSize.mockClear();
    mockSetPosition.mockClear();
    mockClose.mockClear();
    mockRevealItemInDir.mockClear();
    vi.mocked(kvmService.overlayBarDismissNotice).mockClear();
    vi.mocked(kvmService.overlayBarDismissTransfer).mockClear();
    resizeCallbacks = [];
    mockRect = { width: 220.4, height: 32.2 };

    vi.stubGlobal(
      "ResizeObserver",
      class ResizeObserver {
        constructor(cb: () => void) {
          resizeCallbacks.push(cb);
        }
        observe() {}
        disconnect() {}
      },
    );

    Object.defineProperty(window, "screen", {
      configurable: true,
      value: { availWidth: 1920, availHeight: 1080 },
    });

    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
      () =>
        ({
          width: mockRect.width,
          height: mockRect.height,
          top: 0,
          left: 0,
          bottom: mockRect.height,
          right: mockRect.width,
          x: 0,
          y: 0,
          toJSON: () => ({}),
        }) as DOMRect,
    );

    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  const row = (id: string, over: Partial<TransferBarState["transfers"][number]> = {}) => ({
    id,
    kind: "clip" as const,
    name: `${id}.bin`,
    pct: 0,
    status: "awaiting_fetch" as const,
    ...over,
  });

  const button = (text: string) =>
    Array.from(container.querySelectorAll("button")).find((b) => b.textContent === text)!;

  it("sizes window to ceiled content bounding box without outer padding or external shadow, and bottom-centers", async () => {
    await show({ transfers: [row("t-1")], notice: { id: "n1", text: "Clipboard ready" } }, root);

    const wrapper = container.firstElementChild as HTMLElement;
    expect(wrapper).not.toBeNull();
    // No outer padding, margin, or pointer-events-none wrapper
    expect(wrapper.className).not.toMatch(/\b(px-|py-|p-|mx-|my-|m-|pointer-events-none)\b/);
    // No external box-shadow outside pill bounds
    for (const child of Array.from(wrapper.children)) {
      expect((child as HTMLElement).className).not.toContain("shadow-elevated");
    }

    // 220.4 -> 221, 32.2 -> 33; x = round((1920 - 221)/2) = 850, y = 1080 - 33 - 24 = 1023
    expect(mockSetSize).toHaveBeenCalledWith(expect.objectContaining({ width: 221, height: 33 }));
    expect(mockSetPosition).toHaveBeenCalledWith(expect.objectContaining({ x: 850, y: 1023 }));

    // Simulate ResizeObserver firing when width changes (clamped to 340) and height changes
    mockRect = { width: 355.2, height: 68.7 };
    act(() => {
      for (const cb of resizeCallbacks) cb();
    });

    // Clamped width = 340, ceiled height = 69; x = round((1920 - 340)/2) = 790, y = 1080 - 69 - 24 = 987
    expect(mockSetSize).toHaveBeenLastCalledWith(expect.objectContaining({ width: 340, height: 69 }));
    expect(mockSetPosition).toHaveBeenLastCalledWith(expect.objectContaining({ x: 790, y: 987 }));
  });

  it("stays inside a work area that does not start at 0,0", async () => {
    Object.defineProperty(window, "screen", {
      configurable: true,
      value: { availWidth: 1872, availHeight: 1040, availLeft: 48, availTop: 40 },
    });
    await show({ transfers: [row("t-1")], notice: null }, root);
    // x = 48 + round((1872 - 221)/2) = 874, y = 40 + 1040 - 33 - 24 = 1023
    expect(mockSetPosition).toHaveBeenCalledWith(expect.objectContaining({ x: 874, y: 1023 }));
  });

  it("shows what Rust sends and never closes itself", async () => {
    await show({ transfers: [], notice: null }, root);
    expect(container.textContent).toBe("");

    act(() => sendBar({ transfers: [row("a")], notice: null }));
    expect(container.textContent).toContain("a.bin");

    act(() => sendBar({ transfers: [], notice: null }));
    expect(container.textContent).toBe("");
    expect(mockClose).not.toHaveBeenCalled();
  });

  it("a first read that answers late does not undo a newer list", async () => {
    let answer!: (bar: TransferBarState) => void;
    vi.mocked(kvmService.overlayBarState).mockImplementationOnce(
      () => new Promise((resolve) => (answer = resolve)),
    );
    await act(async () => root.render(<TransferBarWindow />));
    act(() => sendBar({ transfers: [row("new")], notice: null }));
    await act(async () => answer({ transfers: [row("old")], notice: null }));
    expect(container.textContent).toContain("new.bin");
    expect(container.textContent).not.toContain("old.bin");
  });

  it("cancelling a row calls kvmCancelTransfer and dismisses it once confirmed", async () => {
    let resolveCancel!: () => void;
    const cancel = vi.mocked(kvmService.kvmCancelTransfer).mockImplementationOnce(
      () => new Promise<void>((resolve) => (resolveCancel = resolve)),
    );
    await show({ transfers: [row("drag-1", { status: "active", pct: 40 })], notice: null }, root);

    await act(async () => button("Cancel").click());
    expect(cancel).toHaveBeenCalledWith("drag-1");
    expect(kvmService.overlayBarDismissTransfer).not.toHaveBeenCalled();

    await act(async () => resolveCancel());
    expect(kvmService.overlayBarDismissTransfer).toHaveBeenCalledWith("drag-1");
  });

  it("dismisses a cancelled row after 3s if kvmCancelTransfer has not confirmed", async () => {
    vi.mocked(kvmService.kvmCancelTransfer).mockImplementationOnce(
      () => new Promise<void>(() => {}),
    );
    await show({ transfers: [row("clip-1")], notice: null }, root);
    vi.useFakeTimers();

    act(() => button("Cancel").click());
    act(() => {
      vi.advanceTimersByTime(TRANSFER_CANCEL_FALLBACK_MS - 1);
    });
    expect(kvmService.overlayBarDismissTransfer).not.toHaveBeenCalled();
    act(() => {
      vi.advanceTimersByTime(1);
    });
    expect(kvmService.overlayBarDismissTransfer).toHaveBeenCalledWith("clip-1");
    vi.useRealTimers();
  });

  it("renders Show in folder only for done rows with savedPath", async () => {
    const saved = "C:\\Downloads\\AnyLeap\\bundle.zip";
    await show(
      {
        transfers: [
          row("f", { kind: "file", pct: 100, status: "done", savedPath: saved }),
          row("c", { pct: 100, status: "done" }),
        ],
        notice: null,
      },
      root,
    );

    const showButtons = Array.from(container.querySelectorAll("button")).filter((b) =>
      b.textContent?.includes("Show in folder"),
    );
    expect(showButtons).toHaveLength(1);
    await act(async () => showButtons[0].click());
    expect(mockRevealItemInDir).toHaveBeenCalledWith(saved);
  });

  it("wraps notices without ellipsis and dismisses the one the user saw", async () => {
    const text = "Secure content can't show in Flex — use your phone";
    await show({ transfers: [], notice: { id: "notice-7", text } }, root);

    const span = Array.from(container.querySelectorAll("span")).find((s) =>
      s.textContent?.includes(text),
    )!;
    expect(span.className).not.toContain("truncate");
    expect(span.className).toContain("whitespace-normal");

    act(() => {
      container.querySelector<HTMLButtonElement>('button[aria-label="Dismiss notice"]')!.click();
    });
    expect(kvmService.overlayBarDismissNotice).toHaveBeenCalledWith("notice-7");
  });
});
