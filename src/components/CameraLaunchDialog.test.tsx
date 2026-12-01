// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "@/store/useAppStore";
import { defaultModeDefaults } from "@/lib/modeSettings";

const mockGetVcamStatus = vi.fn();
const mockRegisterVcam = vi.fn();

vi.mock("@/lib/tauri", () => ({
  listDeviceCameras: vi.fn().mockResolvedValue([]),
  startCameraMirror: vi.fn().mockResolvedValue({ id: "s1", serial: "SER1", pid: 1, started_at: 1, mode: "camera" }),
  getVcamStatus: (...args: unknown[]) => mockGetVcamStatus(...args),
  registerVcam: (...args: unknown[]) => mockRegisterVcam(...args),
}));

import { CameraLaunchDialog } from "./CameraLaunchDialog";

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

describe("CameraLaunchDialog (SPEC-32 Phase 3)", () => {
  let host: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    useAppStore.setState({ modeDefaults: defaultModeDefaults() });
    mockGetVcamStatus.mockReset();
    mockRegisterVcam.mockReset();
  });

  afterEach(() => {
    act(() => root.unmount());
    host.remove();
  });

  it("shows native AnyLeap Camera readiness card and Settings link on Windows 11 when registered", async () => {
    mockGetVcamStatus.mockResolvedValue({
      supported: true,
      registered: true,
      active: false,
      inUse: false,
      consumerCount: 0,
      state: "stopped",
      dllPath: "C:\\ProgramData\\AnyLeap\\vcam\\anyleap_vcam.dll",
    });
    const onOpenSettings = vi.fn();
    const onClose = vi.fn();

    await act(async () => {
      root.render(
        <CameraLaunchDialog
          isOpen
          onClose={onClose}
          serial="SER1"
          deviceName="Pixel 8"
          onOpenSettings={onOpenSettings}
        />,
      );
    });

    expect(host.textContent).toContain("AnyLeap Camera ready");
    expect(host.textContent).toContain(
      "AnyLeap Camera will appear directly in your video-call and browser apps.",
    );
    const link = Array.from(host.querySelectorAll("button")).find(
      (b) => b.textContent === "Virtual camera settings",
    )!;
    expect(link).toBeTruthy();
    await act(async () => link.click());
    expect(onOpenSettings).toHaveBeenCalledTimes(1);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("shows neutral external virtual-camera fallback on Windows 10 with zero third-party names", async () => {
    mockGetVcamStatus.mockResolvedValue({
      supported: false,
      registered: false,
      active: false,
      inUse: false,
      consumerCount: 0,
      state: "unsupported",
      dllPath: null,
    });

    await act(async () => {
      root.render(
        <CameraLaunchDialog isOpen onClose={vi.fn()} serial="SER1" deviceName="Pixel 8" />,
      );
    });

    expect(host.textContent).toContain("Open your external virtual-camera app.");
    expect(host.textContent).not.toMatch(/\b(OBS|Zoom|Discord)\b/i);
  });
});
