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
  getVcamPreviewFrame: vi.fn(async () => null),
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
});
