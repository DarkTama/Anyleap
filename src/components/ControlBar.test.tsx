import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ControlBar, type ControlBarNotice } from "./ControlBar";
import { DEFAULT_CONTROL_CONFIG } from "@/lib/controlConfig";
import { useAppStore } from "@/store/useAppStore";
import {
  listSessions,
  restartWithScreenOff,
  sendKeyevent,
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
    listSessions: vi.fn(async () => []),
    restartWithScreenOff: vi.fn(),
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

  it("calls restartWithScreenOff, updates session + button state, and never sends POWER/SLEEP on failure", async () => {
    const onNotice = vi.fn<(n: ControlBarNotice) => void>();
    vi.mocked(restartWithScreenOff).mockResolvedValueOnce({
      id: "sess-2",
      serial: "TECNO-1",
      pid: 222,
      started_at: 200,
      mode: "display",
      recording_path: null,
      turn_screen_off: true,
    });

    await act(async () => {
      root.render(
        <ControlBar
          serial="TECNO-1"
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

    expect(restartWithScreenOff).toHaveBeenCalledWith("TECNO-1", true);
    expect(sendKeyevent).not.toHaveBeenCalled();
    expect(screenOffBtn().getAttribute("aria-pressed")).toBe("true");
    expect(useAppStore.getState().deviceToggles["TECNO-1"]?.screenOff).toBe(true);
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
        serial: "TECNO-1",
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
          serial="TECNO-1"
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
          serial: "TECNO-1",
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
      screenPowerHandler?.({ payload: { serial: "TECNO-1", off: true } });
    });
    expect(screenOffBtn().getAttribute("aria-pressed")).toBe("true");

    await act(async () => {
      mirrorNoticeHandler?.({
        payload: {
          serial: "TECNO-1",
          text: "Phone is asleep \u2014 press Power on the control bar to wake it",
        },
      });
    });
    expect(onNotice).toHaveBeenCalledWith({
      text: "Phone is asleep \u2014 press Power on the control bar to wake it",
    });
  });
});
