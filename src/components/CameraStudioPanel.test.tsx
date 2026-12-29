import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/lib/tauri", () => ({
  getVcamStatus: vi.fn(async () => ({
    supported: true,
    registered: true,
    enumerable: true,
    active: false,
    inUse: false,
    paused: false,
    consumerCount: 0,
    state: "stopped",
    dllPath: "C:/ProgramData/AnyLeap/vcam/anyleap_vcam.dll",
    lastError: null,
  })),
  listDeviceCameras: vi.fn(async () => [
    { id: "0", facing: "back", resolution: "4080x3072" },
    { id: "1", facing: "front", resolution: "3264x2448" },
  ]),
  startCameraMirror: vi.fn(async () => ({
    id: "vcam-1",
    serial: "SER123",
    mode: "camera",
    title: "AnyLeap Camera",
    width: 1280,
    height: 720,
    startedAt: 1700000000000,
    status: "running",
    pid: 0,
    embedded: false,
  })),
  stopMirror: vi.fn(async () => {}),
  registerVcam: vi.fn(async () => ({
    supported: true,
    registered: true,
    enumerable: true,
    active: false,
    inUse: false,
    paused: false,
    consumerCount: 0,
    state: "stopped",
    dllPath: null,
    lastError: null,
  })),
  startVcamTest: vi.fn(async () => ({
    supported: true,
    registered: true,
    enumerable: true,
    active: true,
    inUse: false,
    paused: false,
    consumerCount: 0,
    state: "test",
    dllPath: null,
    lastError: null,
  })),
  stopVcam: vi.fn(async () => ({
    supported: true,
    registered: true,
    enumerable: true,
    active: false,
    inUse: false,
    paused: false,
    consumerCount: 0,
    state: "stopped",
    dllPath: null,
    lastError: null,
  })),
  setVcamFraming: vi.fn(async () => {}),
  setVcamPaused: vi.fn(async (paused: boolean) => ({
    supported: true,
    registered: true,
    enumerable: true,
    active: true,
    inUse: true,
    paused,
    consumerCount: 1,
    state: paused ? "paused" : "streaming",
    dllPath: null,
    lastError: null,
  })),
  vcamPreviewWatch: vi.fn(async () => 7),
  vcamPreviewUnwatch: vi.fn(async () => {}),
  vcamPreviewDrawn: vi.fn(async () => {}),
  captureVcamPhoto: vi.fn(async () => "C:/Users/Test/Downloads/AnyLeap/AnyLeap_Camera_1700000000.jpg"),
  updateVcamSettings: vi.fn(async () => {}),
  sendCameraShortcut: vi.fn(async () => {}),
}));

import { CameraStudioPanel, clearCameraListCache } from "./CameraStudioPanel";
import { defaultModeDefaults } from "@/lib/modeSettings";
import { useAppStore } from "@/store/useAppStore";
import type { SessionInfo, VcamStatus } from "@/lib/types";
import {
  captureVcamPhoto,
  getVcamStatus,
  listDeviceCameras,
  setVcamFraming,
  setVcamPaused,
  startCameraMirror,
  stopMirror,
  updateVcamSettings,
  vcamPreviewDrawn,
  vcamPreviewUnwatch,
  vcamPreviewWatch,
} from "@/lib/tauri";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let el: HTMLDivElement;

beforeEach(() => {
  vi.clearAllMocks();
  clearCameraListCache();
  el = document.createElement("div");
  document.body.appendChild(el);
  root = createRoot(el);
  useAppStore.setState({
    modeDefaults: defaultModeDefaults(),
    sessions: [],
  });
});

afterEach(() => {
  act(() => {
    root.unmount();
  });
  el.remove();
});

describe("CameraStudioPanel", () => {
  it("says that the phone is using its camera while the PC asks again", async () => {
    vi.mocked(getVcamStatus).mockResolvedValueOnce({
      supported: true,
      registered: true,
      enumerable: true,
      active: true,
      inUse: true,
      paused: false,
      consumerCount: 1,
      state: "phone_camera_busy",
      dllPath: null,
      lastError: null,
    });

    await act(async () => {
      root.render(<CameraStudioPanel serial="companion-abc" deviceName="Phone" />);
    });

    expect(el.querySelector('[role="status"]')?.textContent).toBeTruthy();
    expect(el.textContent).toContain(
      "The phone is using its camera. The picture comes back by itself.",
    );
    expect(el.querySelector("canvas")?.classList.contains("hidden")).toBe(true);
  });

  it("draws the pushed preview pictures, reports each, and stops watching when it goes", async () => {
    vi.mocked(getVcamStatus).mockResolvedValueOnce({
      supported: true,
      registered: true,
      enumerable: true,
      active: true,
      inUse: true,
      paused: false,
      consumerCount: 1,
      state: "streaming",
      dllPath: null,
      lastError: null,
    });
    const close = vi.fn();
    const made = vi.fn();
    vi.stubGlobal(
      "VideoFrame",
      class {
        constructor(data: Uint8Array, init: VideoFrameBufferInit) {
          made(data.length, init.format, init.codedWidth, init.codedHeight, init.colorSpace?.matrix);
        }
        close = close;
      },
    );
    // Width 4, height 2, then its twelve bytes of NV12.
    const picture = [4, 0, 0, 0, 2, 0, 0, 0, ...new Array<number>(12).fill(128)];
    const drawImage = vi.fn();
    const context = vi
      .spyOn(HTMLCanvasElement.prototype, "getContext")
      .mockReturnValue({ drawImage } as unknown as CanvasRenderingContext2D);

    await act(async () => {
      root.render(<CameraStudioPanel serial="SER123" deviceName="Phone" />);
    });
    const push = vi.mocked(vcamPreviewWatch).mock.calls[0][0];
    const canvas = () => el.querySelector("canvas");
    expect(canvas()?.classList.contains("hidden")).toBe(true);
    await act(async () => {
      push(new Uint8Array(picture).buffer);
      push(picture);
      // One that is no picture is still reported, or no other would come.
      push([1, 2, 3]);
    });

    expect(made.mock.calls).toEqual([
      [12, "NV12", 4, 2, "bt709"],
      [12, "NV12", 4, 2, "bt709"],
    ]);
    expect(drawImage).toHaveBeenCalledTimes(2);
    expect(close).toHaveBeenCalledTimes(2);
    expect([canvas()?.width, canvas()?.height]).toEqual([4, 2]);
    expect(canvas()?.classList.contains("hidden")).toBe(false);
    expect(vi.mocked(vcamPreviewDrawn).mock.calls).toEqual([[1], [2], [3]]);

    await act(async () => {
      root.render(<div />);
    });
    expect(vcamPreviewUnwatch).toHaveBeenCalledWith(7);
    context.mockRestore();
    vi.unstubAllGlobals();
  });

  it("renders consistent <select> Camera Lens and status pills", async () => {
    await act(async () => {
      root.render(<CameraStudioPanel serial="SER123" deviceName="ACME X1" />);
    });

    const lensSelect = el.querySelector<HTMLSelectElement>("#vcam-lens");
    expect(lensSelect).toBeTruthy();
    expect(lensSelect?.options.length).toBe(2);
    expect(el.textContent).toContain("Visible to Windows");
    expect(el.textContent).toContain("STANDBY");
  });

  it("persists lens & resolution changes and starts camera with upsertSession", async () => {
    await act(async () => {
      root.render(<CameraStudioPanel serial="SER123" deviceName="ACME X1" />);
    });

    const lensSelect = el.querySelector<HTMLSelectElement>("#vcam-lens")!;
    await act(async () => {
      lensSelect.value = "id:1";
      lensSelect.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(useAppStore.getState().modeDefaults.camera.cameraId).toBe("1");
    expect(useAppStore.getState().modeDefaults.camera.facing).toBe("front");

    const startBtn = Array.from(el.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Start Camera"),
    );
    expect(startBtn).toBeTruthy();
    await act(async () => {
      startBtn?.click();
    });

    expect(startCameraMirror).toHaveBeenCalledTimes(1);
    expect(useAppStore.getState().sessions.some((s) => s.id === "vcam-1")).toBe(true);
  });

  it("updates live framing controls (Rotate, Fit, Reset) and persists them", async () => {
    vi.mocked(getVcamStatus).mockResolvedValueOnce({
      supported: true,
      registered: true,
      enumerable: true,
      active: true,
      inUse: true,
      paused: false,
      consumerCount: 1,
      state: "streaming",
      dllPath: null,
      lastError: null,
    });

    await act(async () => {
      root.render(<CameraStudioPanel serial="SER123" deviceName="ACME X1" />);
    });

    const rotateCw = el.querySelector<HTMLButtonElement>('button[aria-label="Rotate clockwise"]');
    await act(async () => {
      rotateCw?.click();
    });
    expect(useAppStore.getState().modeDefaults.camera.rotationDeg).toBe(90);
    expect(setVcamFraming).toHaveBeenCalledWith(
      expect.objectContaining({ rotationDeg: 90 }),
    );

    const fitRadio = Array.from(el.querySelectorAll<HTMLButtonElement>('[role="radio"]')).find(
      (b) => b.textContent?.includes("Fit (Letterbox)"),
    );
    await act(async () => {
      fitRadio?.click();
    });
    expect(useAppStore.getState().modeDefaults.camera.fitMode).toBe("fit");
    expect(setVcamFraming).toHaveBeenCalledWith(
      expect.objectContaining({ fitMode: "fit" }),
    );
  });

  it("toggles Pause (Freeze Frame) when camera is streaming and shows lastError", async () => {
    vi.mocked(getVcamStatus).mockResolvedValueOnce({
      supported: true,
      registered: true,
      enumerable: true,
      active: true,
      inUse: true,
      paused: false,
      consumerCount: 1,
      state: "streaming",
      dllPath: null,
      lastError: "Mock camera warning",
    });

    await act(async () => {
      root.render(<CameraStudioPanel serial="SER123" deviceName="ACME X1" />);
    });

    expect(el.textContent).toContain("Mock camera warning");

    const pauseBtn = Array.from(el.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Pause"),
    );
    expect(pauseBtn).toBeTruthy();
    await act(async () => {
      pauseBtn?.click();
    });

    expect(setVcamPaused).toHaveBeenCalledWith(true);
    expect(el.textContent).toContain("PAUSED");
  });

  it("populates curated per-camera sizes, caches per serial, and refreshes on demand", async () => {
    useAppStore.setState({
      modeDefaults: {
        ...defaultModeDefaults(),
        camera: { ...defaultModeDefaults().camera, fps: 60 },
      },
      sessions: [],
    });
    vi.mocked(listDeviceCameras).mockResolvedValue([
      {
        id: "0",
        facing: "back",
        resolution: "4096x3072",
        fps: [15, 24, 30],
        sizes: [
          "4096x3072",
          "1920x1088",
          "1920x1080",
          "1584x704",
          "1280x720",
          "640x480",
          "176x144",
        ],
      },
    ]);

    await act(async () => {
      root.render(<CameraStudioPanel serial="SER123" deviceName="ACME X1" />);
    });

    const resSelect = el.querySelector<HTMLSelectElement>("#vcam-res")!;
    const fpsSelect = el.querySelector<HTMLSelectElement>("#vcam-fps")!;
    expect(Array.from(resSelect.options).map((o) => o.value)).toEqual([
      "1920x1080",
      "1280x720",
      "640x480",
    ]);
    expect(Array.from(fpsSelect.options).map((o) => o.value)).toEqual(["15", "24", "30"]);
    expect(useAppStore.getState().modeDefaults.camera.fps).toBe(30);
    expect(listDeviceCameras).toHaveBeenCalledTimes(1);

    // Re-mounting same serial uses cache instead of re-querying ADB.
    await act(async () => {
      root.render(<CameraStudioPanel serial="SER123" deviceName="ACME X1" />);
    });
    expect(listDeviceCameras).toHaveBeenCalledTimes(1);

    // Clicking Refresh lenses forces a fresh query.
    const refreshBtn = el.querySelector<HTMLButtonElement>('button[aria-label="Refresh lenses"]')!;
    await act(async () => {
      refreshBtn.click();
    });
    expect(listDeviceCameras).toHaveBeenCalledTimes(2);
  });

  it("captures a photo and hot-applies resolution changes while streaming", async () => {
    vi.mocked(getVcamStatus).mockResolvedValueOnce({
      supported: true,
      registered: true,
      enumerable: true,
      active: true,
      inUse: true,
      paused: false,
      consumerCount: 1,
      state: "streaming",
      dllPath: null,
      lastError: null,
    });

    await act(async () => {
      root.render(<CameraStudioPanel serial="SER123" deviceName="ACME X1" />);
    });

    const captureBtn = Array.from(el.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Capture"),
    );
    expect(captureBtn).toBeTruthy();
    await act(async () => {
      captureBtn?.click();
    });
    expect(captureVcamPhoto).toHaveBeenCalledTimes(1);
    expect(el.textContent).toContain("AnyLeap_Camera_1700000000.jpg");

    const resSelect = el.querySelector<HTMLSelectElement>("#vcam-res")!;
    await act(async () => {
      resSelect.value = "1920x1080";
      resSelect.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(updateVcamSettings).toHaveBeenCalledWith(
      expect.objectContaining({ size: "1920x1080" }),
    );
  });
});

describe("CameraStudioPanel over the Companion", () => {
  const SERIAL = "companion-abc";
  const status = (over: Partial<VcamStatus> = {}): VcamStatus => ({
    supported: true,
    registered: true,
    enumerable: false,
    active: true,
    inUse: false,
    paused: false,
    consumerCount: 0,
    state: "streaming",
    dllPath: null,
    lastError: null,
    ...over,
  });
  const session = {
    id: "vcam-1",
    serial: SERIAL,
    mode: "camera",
    pid: 0,
    started_at: 0,
  } as SessionInfo;
  const button = (name: string) =>
    Array.from(el.querySelectorAll("button")).find((b) => b.textContent?.trim() === name);
  const panel = (tick = 0) => (
    <CameraStudioPanel serial={SERIAL} deviceName="My phone" autoStartSignal={tick} />
  );
  const render = async (tick = 0) => {
    await act(async () => {
      root.render(panel(tick));
    });
  };

  it("asks for the tap by the phone's name, and Cancel stops", async () => {
    vi.mocked(getVcamStatus).mockResolvedValue(status({ state: "waiting_for_phone" }));
    useAppStore.setState({ sessions: [session] });
    await render();
    expect(el.textContent).toContain("Tap Start camera in the notification on My phone");
    expect(el.textContent).not.toContain("LIVE");
    expect(button("Capture")?.disabled).toBe(true);
    expect(button("Pause")?.disabled).toBe(true);
    await act(async () => button("Cancel")!.click());
    expect(stopMirror).toHaveBeenCalledWith("vcam-1");
  });

  it("has no microphone control, only over the link", async () => {
    vi.mocked(getVcamStatus).mockResolvedValue(status({ active: false, state: "stopped" }));
    await render();
    expect(button("Mic")).toBeUndefined();
    await act(async () => {
      root.render(<CameraStudioPanel serial="SER123" deviceName="Cable phone" />);
    });
    expect(button("Mic")).toBeTruthy();
  });

  it("stops the one camera session even when the phone's serial has changed", async () => {
    vi.mocked(getVcamStatus).mockResolvedValue(status());
    useAppStore.setState({ sessions: [{ ...session, serial: "companion-other" }] });
    await render();
    await act(async () => button("Stop Camera")!.click());
    expect(stopMirror).toHaveBeenCalledWith("vcam-1");
  });

  it("shows why the camera ended and does not ask again by itself", async () => {
    const why = "The camera was declined on the phone.";
    vi.mocked(getVcamStatus).mockResolvedValue(
      status({ active: false, state: "stopped", lastError: why }),
    );
    await render(1);
    expect(startCameraMirror).toHaveBeenCalledTimes(1);
    // The session that start returned is over already: nothing is left behind.
    expect(useAppStore.getState().sessions).toEqual([]);
    // A setting changes, which makes a new start function: still one request.
    await act(async () => {
      useAppStore.getState().updateMode("camera", { fps: 60 });
    });
    expect(startCameraMirror).toHaveBeenCalledTimes(1);
    expect(el.textContent).toContain(why);
    // The next click of the quick action starts again.
    await render(2);
    expect(startCameraMirror).toHaveBeenCalledTimes(2);
  });

  it("writes Rear 0.6x from the zoom field, sends the synthetic id back as it is, and hides Torch where unavailable", async () => {
    vi.mocked(getVcamStatus).mockResolvedValue(status({ active: false, state: "stopped" }));
    vi.mocked(listDeviceCameras).mockResolvedValue([
      {
        id: "0",
        facing: "back",
        resolution: "1920x1080",
        fps: [15, 30],
        sizes: ["1920x1080", "1280x720"],
        torch: true,
      },
      {
        id: "0@0.6",
        facing: "back",
        resolution: "1920x1080",
        fps: [15, 30],
        sizes: ["1920x1080", "1280x720"],
        zoom: 0.6,
        torch: true,
      },
      {
        id: "1",
        facing: "front",
        resolution: "1280x720",
        fps: [30],
        sizes: ["1280x720"],
        torch: false,
      },
    ]);
    // A stale synthetic id from another phone: the facing decides.
    useAppStore.setState({
      modeDefaults: {
        ...defaultModeDefaults(),
        camera: { ...defaultModeDefaults().camera, cameraId: "9@0.5", torch: true },
      },
      sessions: [],
    });

    await render();

    const lensSelect = el.querySelector<HTMLSelectElement>("#vcam-lens")!;
    const labels = Array.from(lensSelect.options).map((o) => o.textContent);
    expect(labels).toEqual([
      "Camera 0 (BACK) — 1920x1080",
      "Rear 0.6x — 1920x1080",
      "Camera 1 (FRONT) — 1280x720",
    ]);
    expect(button("Torch")).toBeTruthy();

    // Selecting Rear 0.6x keeps the phone's synthetic id untouched.
    await act(async () => {
      lensSelect.value = "id:0@0.6";
      lensSelect.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(useAppStore.getState().modeDefaults.camera.cameraId).toBe("0@0.6");
    expect(button("Torch")).toBeTruthy();

    await act(async () => button("Start Camera")!.click());
    expect(startCameraMirror).toHaveBeenCalledWith(
      SERIAL,
      expect.objectContaining({ cameraId: "0@0.6", facing: "back", torch: true }),
    );

    // Front camera has torch=false: Torch switch is hidden and torch turns off.
    await act(async () => {
      lensSelect.value = "id:1";
      lensSelect.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(button("Torch")).toBeUndefined();
    expect(useAppStore.getState().modeDefaults.camera.torch).toBe(false);
  });

  it("offers 60 only for the sizes the phone names for it", async () => {
    vi.mocked(getVcamStatus).mockResolvedValue(status({ active: false, state: "stopped" }));
    vi.mocked(listDeviceCameras).mockResolvedValue([
      {
        id: "0",
        facing: "back",
        resolution: "1920x1080",
        fps: [30],
        sizes: ["1920x1080", "1280x720"],
        highSpeed: ["1280x720"],
      },
    ]);
    await render();
    const rates = () =>
      Array.from(el.querySelector<HTMLSelectElement>("#vcam-fps")!.options).map((o) => o.value);
    expect(rates()).toEqual(["30", "60"]);
    await act(async () => {
      useAppStore.getState().updateMode("camera", { fps: 60 });
    });
    expect(useAppStore.getState().modeDefaults.camera.fps).toBe(60);
    // A size without it: 60 is not offered and the choice goes back to 30.
    await act(async () => {
      useAppStore.getState().updateMode("camera", { size: "1920x1080" });
    });
    expect(rates()).toEqual(["30"]);
    expect(useAppStore.getState().modeDefaults.camera.fps).toBe(30);
  });

  it("says so when the phone records at 30 although 60 was asked", async () => {
    vi.mocked(getVcamStatus).mockResolvedValue(status({ loweredFps: 30 }));
    useAppStore.setState({ sessions: [session] });
    await render();
    await act(async () => {
      useAppStore.getState().updateMode("camera", { fps: 60 });
    });
    expect(el.textContent).toContain("could not record at 60 frames a second");
    expect(el.textContent).toContain("p30");
  });

  it("works with an older Companion that sends neither zoom nor torch", async () => {
    vi.mocked(getVcamStatus).mockResolvedValue(status({ active: false, state: "stopped" }));
    vi.mocked(listDeviceCameras).mockResolvedValue([
      {
        id: "cam:0",
        facing: "back",
        resolution: "1280x720",
        fps: [30],
        sizes: ["1280x720"],
      },
    ]);
    await render();
    const lensSelect = el.querySelector<HTMLSelectElement>("#vcam-lens")!;
    expect(lensSelect.options[0].textContent).toBe("Camera cam:0 (BACK) — 1280x720");
    expect(button("Torch")).toBeTruthy();
    await act(async () => {
      lensSelect.value = "id:cam:0";
      lensSelect.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(useAppStore.getState().modeDefaults.camera.cameraId).toBe("cam:0");
  });
});

describe("what the badge says while there is no running picture", () => {
  const status = (over: Partial<VcamStatus>): VcamStatus => ({
    supported: true,
    registered: true,
    enumerable: true,
    active: true,
    inUse: false,
    paused: false,
    consumerCount: 0,
    state: "streaming",
    dllPath: null,
    lastError: null,
    ...over,
  });
  const button = (name: string) =>
    Array.from(el.querySelectorAll("button")).find((b) => b.textContent?.trim() === name);
  const panel = async (over: Partial<VcamStatus>) => {
    vi.mocked(getVcamStatus).mockResolvedValue(status(over));
    await act(async () => {
      root.render(<CameraStudioPanel serial="companion-abc" deviceName="Phone" />);
    });
  };

  it.each([
    ["phone_camera_busy", "PHONE BUSY"],
    ["reconnecting", "RECONNECTING"],
    ["connecting", "CONNECTING"],
    ["error", "ERROR"],
  ])("%s", async (state, badge) => {
    await panel({ state });
    expect(el.textContent).toContain(badge);
    expect(el.textContent).not.toContain("LIVE");
    expect(button("Capture")?.disabled).toBe(true);
    expect(button("Pause")?.disabled).toBe(true);
    expect(button("Stop Camera")?.disabled).toBe(false);
  });

  it("can still resume a picture paused before the link dropped", async () => {
    await panel({ state: "reconnecting", paused: true });
    expect(button("Resume")?.disabled).toBe(false);
    expect(button("Capture")?.disabled).toBe(true);
  });
});
