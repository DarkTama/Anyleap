import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { StudioDeck } from "../StudioDeck";
import { usePhoneOverviewListener } from "../phoneOverviewStore";
import { useAppStore } from "@/store/useAppStore";
import { useActivityStore } from "@/stores/activityStore";
import { usePhoneHubStore } from "@/stores/phoneHubStore";
import type { PhoneOverview } from "@/types/phone";

let overviewEventCallback: ((event: { payload: { serial: string; overview: PhoneOverview } }) => void) | null = null;

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (eventName: string, cb: (event: any) => void) => {
    if (eventName === "phone-overview") {
      overviewEventCallback = cb;
    }
    return () => {
      if (eventName === "phone-overview") overviewEventCallback = null;
    };
  }),
}));

vi.mock("@tauri-apps/plugin-notification", () => ({
  isPermissionGranted: vi.fn(async () => false),
  requestPermission: vi.fn(async () => "denied"),
  sendNotification: vi.fn(),
}));

vi.mock("@/lib/tauri", () => ({
  getSarStatus: vi.fn(async () => ({ installed: false, accessible: false })),
  pcSoundState: vi.fn(async () => ({ deviceId: "", state: "idle", alsoPlayOnPc: false, pcSpeakers: "unmuted" })),
  onPcSoundState: vi.fn(async () => () => {}),
  phoneSoundState: vi.fn(async () => ({ deviceId: "", state: "idle", why: null })),
  phoneSoundStart: vi.fn(async () => {}),
  phoneSoundStop: vi.fn(async () => {}),
  onPhoneSoundState: vi.fn(async () => () => {}),
  phoneMicState: vi.fn(async () => ({ deviceId: "", state: "idle", why: null, output: null })),
  phoneMicOutputs: vi.fn(async () => []),
  phoneMicStart: vi.fn(async () => {}),
  phoneMicStop: vi.fn(async () => {}),
  onPhoneMicState: vi.fn(async () => () => {}),
  onFlexHomeState: vi.fn(async () => () => {}),
  getVcamStatus: vi.fn(async () => ({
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
  startVcamTest: vi.fn(async () => {}),
  stopVcam: vi.fn(async () => {}),
  setVcamFraming: vi.fn(async () => {}),
  setVcamPaused: vi.fn(async () => {}),
  vcamPreviewWatch: vi.fn(async () => 7),
  vcamPreviewUnwatch: vi.fn(async () => {}),
  vcamPreviewDrawn: vi.fn(async () => {}),
  captureVcamPhoto: vi.fn(async () => ""),
  updateVcamSettings: vi.fn(async () => {}),
  listDeviceCameras: vi.fn(async () => []),
  startCameraMirror: vi.fn(async () => ({})),
  disconnectDevice: vi.fn(async () => {}),
  startMirror: vi.fn(async () => ({})),
  stopMirror: vi.fn(async () => {}),
  getBatteryInfo: vi.fn(async () => ({ level: 44, charging: false })),
  getDeviceDetails: vi.fn(async () => ({
    serial: "192.168.1.24:5555",
    model: "Pixel 8",
    manufacturer: "Google",
    androidVersion: "14",
    connection: "wifi",
  })),
  getSystemResolution: vi.fn(async () => [1920, 1080]),
  resetDeviceDisplay: vi.fn(async () => {}),
  openUrlOnDevice: vi.fn(async () => {}),
  placeCall: vi.fn(async () => ""),
}));

describe("StudioDeck (SPEC-27c Devices tab)", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    overviewEventCallback = null;
    usePhoneHubStore.getState().reset();
    useActivityStore.setState({ activities: [], loaded: true });
    useAppStore.setState({
      devices: [
        {
          serial: "192.168.1.24:5555",
          state: "device",
          model: "Pixel 8",
          product: "shiba",
          hw_serial: "HW-PIXEL",
        },
      ],
      savedDevices: [],
      sessions: [],
      batteryMap: { "192.168.1.24:5555": { level: 44, charging: false } },
      nicknames: {},
      selectedSerial: "192.168.1.24:5555",
      deviceDetailsCache: {},
      repairNeeded: {},
    });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  it("renders battery chip from fallback batteryMap and updates from phone-overview event", async () => {
    // The app mounts the Overview listener, not the deck.
    function Deck() {
      usePhoneOverviewListener();
      return <StudioDeck onOpenPair={vi.fn()} />;
    }
    await act(async () => {
      root.render(<Deck />);
    });

    expect(container.textContent).toContain("44%");
    expect(container.querySelector('[aria-label="Debugging"]')?.textContent).toContain("Wireless");

    await act(async () => {
      overviewEventCallback?.({
        payload: {
          serial: "192.168.1.24:5555",
          overview: {
            model: "Pixel 8",
            brand: "Google",
            androidVersion: "15",
            securityPatch: null,
            battery: { level: 89, charging: true, tempC: 30, health: "good" },
            storage: null,
            ram: null,
            wifi: null,
            cellular: null,
            screen: "on",
            uptimeSecs: 600,
            updatedAtMs: 1700000000000,
          },
        },
      });
    });

    expect(container.textContent).toContain("89%");
    expect(container.textContent).toContain("Android 15");
    expect(usePhoneHubStore.getState().overviewsBySerial["192.168.1.24:5555"]?.battery?.level).toBe(89);
  });

  it("navigates to Phone -> Overview when clicking Open Phone", async () => {
    const onViewPhoneDetails = vi.fn();
    await act(async () => {
      root.render(<StudioDeck onViewPhoneDetails={onViewPhoneDetails} />);
    });

    const btn = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Open Phone"),
    );
    expect(btn).toBeDefined();

    act(() => {
      btn?.click();
    });
    expect(onViewPhoneDetails).toHaveBeenCalledWith("192.168.1.24:5555");
  });

  it("shows a phone only the Companion reaches as connected, with its details", async () => {
    useAppStore.setState({
      devices: [
        {
          serial: "companion-abc",
          state: "companion",
          model: "Model",
          product: null,
          hw_serial: "HW1",
          companion: {
            deviceId: "abc",
            name: "Phone",
            connected: true,
            rttMs: 5,
            debug: null,
            foreignAdb: false,
            linkQuestion: null,
          },
        },
      ],
      batteryMap: {},
      selectedSerial: "companion-abc",
    });
    const onViewPhoneDetails = vi.fn();
    await act(async () => {
      root.render(<StudioDeck onViewPhoneDetails={onViewPhoneDetails} />);
    });
    expect(container.textContent).not.toContain("Offline");
    expect(container.textContent).not.toContain("Phone details need a connection");
    act(() => {
      Array.from(container.querySelectorAll("button"))
        .find((b) => b.textContent?.includes("Open Phone"))
        ?.click();
    });
    expect(onViewPhoneDetails).toHaveBeenCalledWith("companion-abc");
  });
});
