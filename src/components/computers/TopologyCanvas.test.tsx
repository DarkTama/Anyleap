import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TopologyCanvas } from "./TopologyCanvas";
import { useKvmStore } from "@/stores/kvmStore";
import { useAppStore } from "@/store/useAppStore";
import { DEFAULT_TRANSFER_FOLDERS } from "@/lib/transferFolders";
import * as kvmService from "@/services/kvmService";
import { unionRect } from "./topologyLayout";
import type { MonitorDisplay } from "@/types/kvm";

function dispatchPointer(
  target: Element,
  type: "pointerdown" | "pointermove" | "pointerup",
  coords: { clientX: number; clientY: number; pointerId?: number }
) {
  const PointerCtor =
    typeof PointerEvent !== "undefined" ? PointerEvent : MouseEvent;
  const evt = new PointerCtor(type, {
    bubbles: true,
    cancelable: true,
    clientX: coords.clientX,
    clientY: coords.clientY,
    button: 0,
    ...(typeof PointerEvent !== "undefined"
      ? { pointerId: coords.pointerId ?? 1, pointerType: "mouse" }
      : {}),
  });
  if (typeof (evt as unknown as { pointerId?: number }).pointerId !== "number") {
    Object.defineProperty(evt, "pointerId", { value: coords.pointerId ?? 1 });
  }
  target.dispatchEvent(evt);
}

describe("TopologyCanvas (SPEC-24)", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    localStorage.clear();
    useKvmStore.getState().reset();
    vi.restoreAllMocks();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);

    useKvmStore.setState({
      status: {
        is_host_running: false,
        port: 4177,
        security_pin: "",
        connected_peers: ["Laptop"],
        is_input_trapped: false,
        local_id: "main-pc",
        local_name: "MainPC",
        linked_peer: { computer_id: "peer-1", name: "Laptop", role: "main" },
        monitors: [
          {
            id: "\\\\.\\DISPLAY1",
            device_name: "\\\\.\\DISPLAY1",
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            is_primary: true,
          },
          {
            id: "\\\\.\\DISPLAY2",
            device_name: "\\\\.\\DISPLAY2",
            x: 1920,
            y: -420,
            width: 1080,
            height: 1920,
            is_primary: false,
          },
        ],
      },
      topology: {
        computers: [
          {
            id: "main-pc",
            name: "MainPC",
            is_local: true,
            bounds: { x: 0, y: -420, width: 3000, height: 1920 },
            monitors: [
              {
                id: "\\\\.\\DISPLAY1",
                device_name: "\\\\.\\DISPLAY1",
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
                is_primary: true,
              },
              {
                id: "\\\\.\\DISPLAY2",
                device_name: "\\\\.\\DISPLAY2",
                x: 1920,
                y: -420,
                width: 1080,
                height: 1920,
                is_primary: false,
              },
            ],
          },
          {
            id: "peer-1",
            name: "Laptop",
            is_local: false,
            bounds: { x: 0, y: 1080, width: 1920, height: 1200 },
            monitors: [
              {
                id: "\\\\.\\DISPLAY1",
                device_name: "\\\\.\\DISPLAY1",
                x: 0,
                y: 0,
                width: 1920,
                height: 1200,
                is_primary: true,
              },
            ],
          },
        ],
        links: [
          {
            from_id: "main-pc",
            from_edge: "bottom",
            to_id: "peer-1",
            to_edge: "top",
            deadzone_px: 48,
            resistance_ms: 120,
          },
        ],
        remote_origin: { x: 0, y: 1080 },
      },
    });
  });

  /** The poll after a layout was sent. */
  function mockRust() {
    const { status, topology } = useKvmStore.getState();
    vi.spyOn(kvmService, "kvmGetStatus").mockResolvedValue(status);
    vi.spyOn(kvmService, "kvmState").mockResolvedValue({
      prefs: null,
      topology,
      linking: null,
      autoLinkBlocked: {},
      layoutNotice: null,
      saveError: null,
    });
  }

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
  });

  it("renders per-monitor gold seam highlights and updates remote_origin via preset buttons", async () => {
    const updateTopoSpy = vi
      .spyOn(kvmService, "kvmSetLayout")
      .mockResolvedValue(undefined);
    mockRust();

    await act(async () => {
      root.render(<TopologyCanvas />);
    });

    // At (0, 1080) under DISPLAY1, Tama's layout forms 2 seams: bottom + left
    const seams = container.querySelectorAll('[data-testid="seam-highlight"]');
    expect(seams).toHaveLength(2);
    expect(seams[0].getAttribute("data-seam-side")).toBe("bottom");
    expect(seams[1].getAttribute("data-seam-side")).toBe("left");

    const leftBtn = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent === "Left"
    )!;
    await act(async () => {
      leftBtn.click();
    });

    expect(updateTopoSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        remote_origin: { x: -1920, y: -420 },
      }),
      true
    );
  });

  it("supports pointer-capture drag snapping and rejects overlapping drops", async () => {
    const updateTopoSpy = vi
      .spyOn(kvmService, "kvmSetLayout")
      .mockResolvedValue(undefined);
    mockRust();

    await act(async () => {
      root.render(<TopologyCanvas />);
    });

    const linkedBlock = container.querySelector(
      '[data-testid="linked-pc-block"]'
    ) as HTMLDivElement;
    expect(linkedBlock).toBeTruthy();

    // 1) Drag deeply up into Main DISPLAY1 (overlap) and release -> rejected, no save
    await act(async () => {
      dispatchPointer(linkedBlock, "pointerdown", { clientX: 200, clientY: 200 });
    });
    // Transition must be disabled while dragging
    expect(linkedBlock.className).not.toContain("canvas-snap-transition");

    await act(async () => {
      dispatchPointer(linkedBlock, "pointermove", { clientX: 200, clientY: 120 });
    });
    expect(container.textContent).toContain("Overlaps Main PC");

    await act(async () => {
      dispatchPointer(linkedBlock, "pointerup", { clientX: 200, clientY: 120 });
    });
    expect(updateTopoSpy).not.toHaveBeenCalled();
    expect(linkedBlock.className).toContain("canvas-snap-transition");

    // 2) Drag slightly left (-12px screen -> within 24px snap to x=-100 or similar while keeping y=1080 seam)
    // Wait: at default canvasSize (760x320, padding 36 -> availW=688, availH=248; totalW=3000, totalH=2700 -> scale=248/2700=0.09185).
    // Moving clientX by -20px moves dxPhys = -218px, dyPhys = 5px (within 24px snap of y=1080!).
    await act(async () => {
      dispatchPointer(linkedBlock, "pointerdown", { clientX: 200, clientY: 200 });
      dispatchPointer(linkedBlock, "pointermove", { clientX: 180, clientY: 201 });
      dispatchPointer(linkedBlock, "pointerup", { clientX: 180, clientY: 201 });
    });

    expect(updateTopoSpy).toHaveBeenCalledTimes(1);
    const saved = updateTopoSpy.mock.calls[0][0];
    expect(saved.remote_origin?.y).toBe(1080);
    expect(saved.remote_origin?.x).toBeLessThan(0);
  });

  it("displays and dismisses the monitor-change notice", async () => {
    act(() => {
      useKvmStore.setState({
        monitorChangeNotice: "Display layout changed on Main PC — reset to BOTTOM preset.",
      });
    });

    vi.spyOn(kvmService, "kvmDismissLayoutNotice").mockResolvedValue(undefined);
    await act(async () => {
      root.render(<TopologyCanvas />);
    });

    const notice = container.querySelector('[role="status"]');
    expect(notice?.textContent).toContain("Display layout changed on Main PC");

    const dismissBtn = container.querySelector(
      'button[aria-label="Dismiss monitor change notice"]'
    ) as HTMLButtonElement;
    await act(async () => {
      dismissBtn.click();
    });

    expect(container.querySelector('[role="status"]')).toBeNull();
  });

  it("shows an extra Custom chip for a stored dwell or deadzone that is not a chip value", async () => {
    act(() => {
      useKvmStore.setState({
        settings: { ...useKvmStore.getState().settings, cornerDeadzonePx: 60, edgeResistanceMs: 50 },
      });
    });
    await act(async () => {
      root.render(<TopologyCanvas />);
    });
    const labels = Array.from(container.querySelectorAll("button")).map((b) => b.textContent);
    expect(labels).toContain("Custom: 60px");
    expect(labels).toContain("Custom: 50ms");
    expect(labels).not.toContain("Custom: 48px");
  });

  it("reads live receive folder for drop overlay without crashing", async () => {
    useAppStore.getState().setTransferFolders({
      ...DEFAULT_TRANSFER_FOLDERS,
      receiveDir: "D:\\CustomDrop",
    });
    await act(async () => {
      root.render(<TopologyCanvas />);
    });
    expect(container.textContent).not.toContain("AnyLeap_Transfers");
  });
});

describe("TopologyCanvas at real size (SPEC-40)", () => {
  let container: HTMLDivElement;
  let root: Root;

  const screen = (
    id: string,
    px: [number, number],
    mm?: [number, number],
    at: [number, number] = [0, 0]
  ): MonitorDisplay => ({
    id,
    device_name: id,
    x: at[0],
    y: at[1],
    width: px[0],
    height: px[1],
    is_primary: at[0] === 0 && at[1] === 0,
    ...(mm ? { mm } : {}),
  });
  const monitor = screen("M", [1920, 1080], [530, 290]);
  const laptop = screen("L", [1920, 1200], [302, 188]);

  const node = (id: string, monitors: MonitorDisplay[]) => ({
    id,
    name: id,
    is_local: id === "main-pc",
    bounds: unionRect(monitors),
    monitors,
  });

  function link(
    main: MonitorDisplay[],
    linked: MonitorDisplay[] | null,
    origin: { x: number; y: number } | null,
    unit: "px" | "desk"
  ) {
    useKvmStore.setState({
      topology: {
        computers: [node("main-pc", main), ...(linked ? [node("peer-1", linked)] : [])],
        links: linked
          ? [{ from_id: "main-pc", from_edge: "right", to_id: "peer-1", to_edge: "left" }]
          : [],
        remote_origin: origin,
        origin_unit: unit,
      },
    });
  }

  const show = () =>
    act(async () => {
      root.render(<TopologyCanvas />);
    });
  const block = () =>
    container.querySelector('[data-testid="linked-pc-block"]') as HTMLDivElement;
  const box = (title: string, scope: Element = container) => {
    const el = scope.querySelector(`[title="${title}"]`) as HTMLDivElement;
    return {
      left: parseFloat(el.style.left),
      top: parseFloat(el.style.top),
      width: parseFloat(el.style.width),
      height: parseFloat(el.style.height),
      text: el.textContent,
    };
  };
  const pointer = (type: "pointerdown" | "pointermove" | "pointerup", x: number, y: number) =>
    act(async () => {
      dispatchPointer(block(), type, { clientX: x, clientY: y });
    });
  const spyLayout = () => {
    const { status, topology } = useKvmStore.getState();
    vi.spyOn(kvmService, "kvmGetStatus").mockResolvedValue(status);
    vi.spyOn(kvmService, "kvmState").mockResolvedValue({
      prefs: null,
      topology,
      linking: null,
      autoLinkBlocked: {},
      layoutNotice: null,
      saveError: null,
    });
    return vi.spyOn(kvmService, "kvmSetLayout").mockResolvedValue(undefined);
  };

  const PLACE = "Place the screens as they stand on your desk.";
  const NO_SIZE = "One screen does not report its size, so the layout uses pixels.";

  beforeEach(() => {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    localStorage.clear();
    useKvmStore.getState().reset();
    vi.restoreAllMocks();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
  });

  it("draws the smaller screen smaller and names both sizes", async () => {
    link([monitor], [laptop], { x: 5300, y: 604 }, "desk");
    await show();

    const big = box("M");
    const small = box("L", block());
    expect(small.width / big.width).toBeCloseTo(3020 / 5300);
    expect(small.height / big.height).toBeCloseTo(1880 / 2900);
    expect(big.text).toContain('1920×1080 · 24"');
    expect(small.text).toContain('1920×1200 · 14"');
    expect(container.textContent).toContain(PLACE);
    expect(container.textContent).not.toContain(NO_SIZE);
    expect(container.querySelectorAll('[data-testid="seam-highlight"]')).toHaveLength(1);
  });

  it("sends the unit with a dragged origin and with a preset", async () => {
    link([monitor], [laptop], { x: 5300, y: 604 }, "desk");
    const sent = spyLayout();
    await show();
    const scale = box("M").width / 5300;

    await pointer("pointerdown", 200, 200);
    await pointer("pointermove", 200, 200 + 300 * scale);
    await pointer("pointerup", 200, 200 + 300 * scale);
    expect(sent.mock.calls[0][0]).toMatchObject({
      remote_origin: { x: 5300, y: 904 },
      origin_unit: "desk",
    });
    // Bounds stay in pixels: they are not drawn from the desk.
    expect(sent.mock.calls[0][0].computers[1].bounds).toEqual(unionRect([laptop]));

    const left = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent === "Left"
    )!;
    await act(async () => {
      left.click();
    });
    expect(sent.mock.calls[1][0]).toMatchObject({
      remote_origin: { x: -3020, y: 0 },
      origin_unit: "desk",
    });
  });

  it("submits nothing for a click without movement", async () => {
    link([monitor], [laptop], { x: 5300, y: 604 }, "desk");
    const sent = spyLayout();
    await show();

    await pointer("pointerdown", 200, 200);
    await pointer("pointerup", 200, 200);
    expect(sent).not.toHaveBeenCalled();
  });

  it("submits nothing for a click whose move event carries no movement", async () => {
    // Close enough to the aligned place that a snap would pull it there.
    link([monitor], [laptop], { x: 5300, y: 30 }, "desk");
    const sent = spyLayout();
    await show();

    await pointer("pointerdown", 200, 200);
    await pointer("pointermove", 200, 200);
    await pointer("pointerup", 200, 200);
    expect(sent).not.toHaveBeenCalled();
    expect(box("L", block()).top).toBeCloseTo(0);
    expect(box("M").top + (30 * box("M").width) / 5300).toBeCloseTo(
      parseFloat(block().style.top)
    );
  });

  it("submits nothing for a drag that ends where it began", async () => {
    link([monitor], [laptop], { x: 5300, y: 604 }, "desk");
    const sent = spyLayout();
    await show();

    await pointer("pointerdown", 200, 200);
    await pointer("pointermove", 200, 215);
    await pointer("pointermove", 200, 200);
    await pointer("pointerup", 200, 200);
    expect(sent).not.toHaveBeenCalled();
  });

  it("drops a drag when the unit changes under it", async () => {
    link([monitor], [laptop], { x: 5300, y: 604 }, "desk");
    const sent = spyLayout();
    await show();

    await pointer("pointerdown", 200, 200);
    await pointer("pointermove", 200, 215);
    await act(async () => {
      link([monitor], [screen("L", [1920, 1200])], { x: 1920, y: 0 }, "px");
    });
    // Let go with no further move: what was dragged so far is in the old unit.
    await pointer("pointerup", 200, 215);

    expect(sent).not.toHaveBeenCalled();
    const big = box("M");
    const small = box("L", block());
    expect(small.height / big.height).toBeCloseTo(1200 / 1080);
    expect(parseFloat(block().style.left)).toBeCloseTo(big.left + big.width);
  });

  it("uses pixels and says why when one size is missing", async () => {
    link([monitor], [screen("L", [1920, 1200])], { x: 1920, y: 0 }, "px");
    const sent = spyLayout();
    await show();

    expect(container.textContent).toContain(NO_SIZE);
    expect(container.textContent).not.toContain(PLACE);
    expect(box("M").text).toContain('1920×1080 · 24"');
    expect(box("L", block()).text).not.toContain('"');
    expect(box("L", block()).height / box("M").height).toBeCloseTo(1200 / 1080);

    const top = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent === "Top"
    )!;
    await act(async () => {
      top.click();
    });
    expect(sent.mock.calls[0][0]).toMatchObject({
      remote_origin: { x: 0, y: -1200 },
      origin_unit: "px",
    });
  });

  it("has no line about a size without a Linked PC", async () => {
    link([screen("M", [1920, 1080])], null, null, "px");
    await show();
    expect(container.textContent).not.toContain(NO_SIZE);
    expect(box("M").text).toContain("1920×1080");
  });

  it("has no line about a size before the Linked PC reports its monitors", async () => {
    link([monitor], [], { x: 5300, y: 604 }, "desk");
    await show();
    expect(container.textContent).not.toContain(NO_SIZE);
    // The desk origin means nothing between pixel rectangles: the preset on the link's side.
    const big = box("M");
    expect(parseFloat(block().style.left)).toBeCloseTo(big.left + big.width);
    expect(parseFloat(block().style.top)).toBeCloseTo(big.top);
  });

  it("draws a portrait monitor beside a landscape one", async () => {
    // Its display data gives the sizes of the landscape position.
    const portrait = screen("P", [1080, 1920], [530, 290], [1920, -420]);
    link([monitor, portrait], [laptop], { x: -3020, y: 500 }, "desk");
    await show();
    const tall = box("P");
    expect(tall.width / tall.height).toBeCloseTo(2900 / 5300);
    expect(tall.width / box("M").width).toBeCloseTo(2900 / 5300);
    expect(tall.text).toContain('1080×1920 · 24"');
  });

  it("marks the dead zone at the ends of the open edge", async () => {
    // The laptop covers part of the right edge; all of that edge lets the cursor through.
    link([monitor], [laptop], { x: 5300, y: 604 }, "desk");
    await show();
    const big = box("M");
    const marks = Array.from(
      container.querySelectorAll<HTMLDivElement>('[data-testid="deadzone-mark"]')
    ).map((el) => ({ top: parseFloat(el.style.top), height: parseFloat(el.style.height) }));
    expect(marks).toHaveLength(2);
    expect(marks[0].top).toBeCloseTo(big.top);
    expect(marks[1].top + marks[1].height).toBeCloseTo(big.top + big.height);
  });
});
