import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ControlBar, type ControlBarNotice } from "./ControlBar";
import { DEFAULT_CONTROL_CONFIG } from "@/lib/controlConfig";
import { useAppStore } from "@/store/useAppStore";
import {
  endCall,
  getCallActive,
  listSessions,
  restartWithScreenOff,
  sendCameraShortcut,
  toggleFlexOrientation,
  sendKeyevent,
  startRecording,
  stopMirror,
  stopRecording,
} from "@/lib/tauri";
import type { SessionInfo } from "@/lib/types";

let screenPowerHandler: ((e: { payload: { serial: string; off: boolean } }) => void) | null = null;
let sessionStartedHandler: ((e: { payload: SessionInfo }) => void) | null = null;
let mirrorNoticeHandler: ((e: { payload: { serial: string; text: string } }) => void) | null = null;

vi.mock("@/lib/tauri", async (importOriginal) => {
  const orig = await importOriginal<typeof import("@/lib/tauri")>();
  return {
    ...orig,
    phoneLinkDnd: vi.fn(async () => null),
    phoneLinkSetDnd: vi.fn(async () => "done"),
    getScrollStyle: vi.fn(async () => "smooth"),
    getCallActive: vi.fn(async () => false),
    endCall: vi.fn(async () => {}),
    sendCameraShortcut: vi.fn(async () => {}),
    toggleFlexOrientation: vi.fn(async () => "portrait"),
    listSessions: vi.fn(async () => []),
    restartWithScreenOff: vi.fn(),
    startRecording: vi.fn(),
    stopRecording: vi.fn(),
    stopMirror: vi.fn(async () => {}),
    sendKeyevent: vi.fn(async () => {}),
    onScreenPower: vi.fn(async (cb: (e: { payload: { serial: string; off: boolean } }) => void) => {
      screenPowerHandler = cb;
      return () => {};
    }),
    onSessionStarted: vi.fn(async (cb: (e: { payload: SessionInfo }) => void) => {
      sessionStartedHandler = cb;
      return () => {};
    }),
    onMirrorNotice: vi.fn(async (cb: (e: { payload: { serial: string; text: string } }) => void) => {
      mirrorNoticeHandler = cb;
      return () => {};
    }),
  };
});

describe("ControlBar screenOff toggle", () => {
  let host: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    vi.clearAllMocks();
    screenPowerHandler = null;
    sessionStartedHandler = null;
    mirrorNoticeHandler = null;
    useAppStore.setState({
      sessions: [],
      deviceToggles: {},
      error: null,
    });
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    host.remove();
  });

  const screenOffBtn = () =>
    host.querySelector<HTMLButtonElement>(
      'button[aria-label="Turn phone screen off (keep mirroring)"]',
    )!;

  it("acts on the session its window shows, not on an app's own window", async () => {
    const mirrored: SessionInfo = {
      id: "mirrored",
      serial: "ACME-1",
      pid: 1,
      started_at: 1,
      mode: "display",
      recording_path: null,
      turn_screen_off: false,
      embedded: true,
      windowless: false,
    };
    // Started later, records and has the screen off: none of it is this window's.
    const app: SessionInfo = {
      ...mirrored,
      id: "app",
      started_at: 2,
      embedded: false,
      windowless: true,
      recording_path: "C:/Videos/app.mp4",
      turn_screen_off: true,
    };
    useAppStore.setState({ sessions: [app, mirrored] });
    vi.mocked(listSessions).mockResolvedValue([app, mirrored]);
    vi.mocked(startRecording).mockResolvedValue(mirrored);
    vi.mocked(restartWithScreenOff).mockResolvedValue(mirrored);
    await act(async () => {
      root.render(
        <ControlBar serial="ACME-1" config={DEFAULT_CONTROL_CONFIG} orientation="vertical" />,
      );
    });
    expect(screenOffBtn().getAttribute("aria-pressed")).toBe("false");
    await act(async () => {
      sessionStartedHandler?.({ payload: app });
    });
    expect(screenOffBtn().getAttribute("aria-pressed")).toBe("false");
    await act(async () => {
      screenOffBtn().click();
    });
    expect(restartWithScreenOff).toHaveBeenCalledWith("ACME-1", true, "mirrored");
    await act(async () => {
      host.querySelector<HTMLButtonElement>('button[aria-label="Record screen"]')!.click();
    });
    expect(startRecording).toHaveBeenCalledWith("ACME-1", "mirrored");
    expect(stopRecording).not.toHaveBeenCalled();
    vi.mocked(listSessions).mockResolvedValue([]);
  });

  it("stops the camera, not the mirroring of the same phone", async () => {
    const mirrored: SessionInfo = {
      id: "mirrored",
      serial: "ACME-1",
      pid: 1,
      started_at: 1,
      mode: "display",
      recording_path: null,
    };
    vi.mocked(listSessions).mockResolvedValue([mirrored, { ...mirrored, id: "cam", mode: "camera" }]);
    await act(async () => {
      root.render(
        <ControlBar
          serial="ACME-1"
          config={DEFAULT_CONTROL_CONFIG}
          orientation="vertical"
          sessionMode="camera"
        />,
      );
    });
    await act(async () => {
      host.querySelector<HTMLButtonElement>('button[aria-label="Stop camera"]')!.click();
    });
    expect(stopMirror).toHaveBeenCalledWith("cam");
    vi.mocked(listSessions).mockResolvedValue([]);
  });

  it("calls restartWithScreenOff, updates session + button state, and never sends POWER/SLEEP on failure", async () => {
    const onNotice = vi.fn<(n: ControlBarNotice) => void>();
    vi.mocked(restartWithScreenOff).mockResolvedValueOnce({
      id: "sess-2",
      serial: "ACME-1",
      pid: 222,
      started_at: 200,
      mode: "display",
      recording_path: null,
      turn_screen_off: true,
    });

    await act(async () => {
      root.render(
        <ControlBar
          serial="ACME-1"
          config={DEFAULT_CONTROL_CONFIG}
          orientation="vertical"
          sessionMode="display"
          onNotice={onNotice}
        />,
      );
    });

    expect(screenOffBtn().getAttribute("aria-pressed")).toBe("false");

    await act(async () => {
      screenOffBtn().click();
    });

    expect(restartWithScreenOff).toHaveBeenCalledWith("ACME-1", true);
    expect(sendKeyevent).not.toHaveBeenCalled();
    expect(screenOffBtn().getAttribute("aria-pressed")).toBe("true");
    expect(useAppStore.getState().deviceToggles["ACME-1"]?.screenOff).toBe(true);
    expect(useAppStore.getState().sessions.some((s) => s.id === "sess-2")).toBe(true);

    // Backend failure surfaces error and must NEVER fall back to SLEEP/POWER keyevents.
    vi.mocked(restartWithScreenOff).mockRejectedValueOnce(new Error("restart failed"));
    await act(async () => {
      screenOffBtn().click();
    });
    expect(sendKeyevent).not.toHaveBeenCalled();
    expect(screenOffBtn().getAttribute("aria-pressed")).toBe("true");
    expect(useAppStore.getState().error).toContain("restart failed");
  });

  it("syncs button state from listSessions, session-started, screen-power, and surfaces mirror-notice", async () => {
    const onNotice = vi.fn<(n: ControlBarNotice) => void>();
    vi.mocked(listSessions).mockResolvedValueOnce([
      {
        id: "sess-1",
        serial: "ACME-1",
        pid: 111,
        started_at: 100,
        mode: "display",
        recording_path: null,
        turn_screen_off: true,
      },
    ]);

    await act(async () => {
      root.render(
        <ControlBar
          serial="ACME-1"
          config={DEFAULT_CONTROL_CONFIG}
          orientation="vertical"
          sessionMode="display"
          onNotice={onNotice}
        />,
      );
    });

    expect(screenOffBtn().getAttribute("aria-pressed")).toBe("true");

    await act(async () => {
      sessionStartedHandler?.({
        payload: {
          id: "sess-3",
          serial: "ACME-1",
          pid: 333,
          started_at: 300,
          mode: "display",
          recording_path: null,
          turn_screen_off: false,
        },
      });
    });
    expect(screenOffBtn().getAttribute("aria-pressed")).toBe("false");

    await act(async () => {
      screenPowerHandler?.({ payload: { serial: "ACME-1", off: true } });
    });
    expect(screenOffBtn().getAttribute("aria-pressed")).toBe("true");

    await act(async () => {
      mirrorNoticeHandler?.({
        payload: {
          serial: "ACME-1",
          text: "Phone is asleep \u2014 press Power on the control bar to wake it",
        },
      });
    });
    expect(onNotice).toHaveBeenCalledWith({
      text: "Phone is asleep \u2014 press Power on the control bar to wake it",
    });
  });

  it("sends control bar keys to its named session with two Flex sessions and a camera open", async () => {
    const flex1: SessionInfo = {
      id: "flex-1",
      serial: "ACME-1",
      pid: 1,
      started_at: 1,
      mode: "display",
      embedded: true,
    };
    const flex2: SessionInfo = {
      id: "flex-2",
      serial: "ACME-1",
      pid: 2,
      started_at: 2,
      mode: "display",
      embedded: false,
    };
    const cam: SessionInfo = {
      id: "cam-1",
      serial: "ACME-1",
      pid: 3,
      started_at: 3,
      mode: "camera",
      embedded: false,
    };
    useAppStore.setState({ sessions: [flex1, flex2, cam] });
    vi.mocked(listSessions).mockResolvedValue([flex1, flex2, cam]);

    await act(async () => {
      root.render(
        <ControlBar
          serial="ACME-1"
          sessionId="flex-1"
          config={DEFAULT_CONTROL_CONFIG}
          orientation="vertical"
          flexDisplay={true}
        />,
      );
    });

    await act(async () => {
      host.querySelector<HTMLButtonElement>('button[aria-label="Back"]')?.click();
      host.querySelector<HTMLButtonElement>('button[aria-label="Home"]')?.click();
      host.querySelector<HTMLButtonElement>('button[aria-label="Recent apps"]')?.click();
    });

    expect(vi.mocked(sendKeyevent)).toHaveBeenCalledWith("ACME-1", 4, "flex-1");
    expect(vi.mocked(sendKeyevent)).toHaveBeenCalledWith("ACME-1", 3, "flex-1");
    expect(vi.mocked(sendKeyevent)).toHaveBeenCalledWith("ACME-1", 187, "flex-1");
  });

  it("does not toggle camera screenOff when the power keyevent fails", async () => {
    vi.mocked(sendKeyevent).mockRejectedValueOnce(new Error("key failed"));
    useAppStore.setState({
      sessions: [
        { id: "cam-1", serial: "ACME-1", pid: 3, started_at: 1, mode: "camera" },
      ],
      deviceToggles: { "ACME-1": { screenOff: false } },
      error: null,
    });
    await act(async () => {
      root.render(
        <ControlBar
          serial="ACME-1"
          sessionId="cam-1"
          config={DEFAULT_CONTROL_CONFIG}
          orientation="vertical"
          sessionMode="camera"
        />,
      );
    });
    await act(async () => {
      screenOffBtn().click();
    });
    expect(vi.mocked(sendKeyevent)).toHaveBeenCalledWith("ACME-1", 26, "cam-1");
    expect(useAppStore.getState().deviceToggles["ACME-1"]?.screenOff).toBe(false);
    expect(useAppStore.getState().error).toContain("key failed");
  });

  it("names its own session for every other button too, with other sessions open", async () => {
    const base = { serial: "ACME-1", recording_path: null, turn_screen_off: false };
    const flex1: SessionInfo = { ...base, id: "flex-1", pid: 1, started_at: 1, mode: "display", embedded: true };
    const flex2: SessionInfo = { ...base, id: "flex-2", pid: 2, started_at: 2, mode: "display", embedded: false };
    const cam: SessionInfo = { ...base, id: "cam-1", pid: 3, started_at: 3, mode: "camera", embedded: false };
    useAppStore.setState({ sessions: [flex1, flex2, cam] });
    vi.mocked(listSessions).mockResolvedValue([flex1, flex2, cam]);
    vi.mocked(getCallActive).mockResolvedValueOnce(true);
    vi.mocked(startRecording).mockResolvedValue(flex1);
    vi.mocked(restartWithScreenOff).mockResolvedValue(flex1);
    const press = async (label: string) => {
      const button = host.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`);
      expect(button, label).not.toBeNull();
      await act(async () => {
        button!.click();
      });
    };
    const bar = (sessionId: string, camera: boolean) => (
      <ControlBar
        key={sessionId}
        serial="ACME-1"
        sessionId={sessionId}
        config={DEFAULT_CONTROL_CONFIG}
        orientation="vertical"
        sessionMode={camera ? "camera" : "display"}
        showOrientToggle={!camera}
        flexDisplay={!camera}
      />
    );

    await act(async () => {
      root.render(bar("flex-1", false));
    });
    await press("Switch to portrait");
    await press("End call");
    await press("Record screen");
    await press("Turn phone screen off (keep mirroring)");
    expect(toggleFlexOrientation).toHaveBeenCalledWith("ACME-1", "flex-1");
    expect(endCall).toHaveBeenCalledWith("ACME-1", "flex-1");
    expect(startRecording).toHaveBeenCalledWith("ACME-1", "flex-1");
    expect(restartWithScreenOff).toHaveBeenCalledWith("ACME-1", true, "flex-1");

    await act(async () => {
      root.render(bar("cam-1", true));
    });
    await press("Torch");
    await press("Zoom in");
    await press("Zoom out");
    expect(vi.mocked(sendCameraShortcut).mock.calls).toEqual([
      ["ACME-1", "torch_on", "cam-1"],
      ["ACME-1", "zoom_in", "cam-1"],
      ["ACME-1", "zoom_out", "cam-1"],
    ]);
  });
});
