import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EmbeddedMirrorWindow } from "./EmbeddedMirrorWindow";
import { useAppStore } from "@/store/useAppStore";
import { embedMirror, stopMirror, toggleFlexOrientation } from "@/lib/tauri";
import { defaultModeDefaults } from "@/lib/modeSettings";
import type { FlexHomeState, SessionExited, SessionInfo } from "@/lib/types";

let startedHandler: ((e: { payload: SessionInfo }) => void) | null = null;
let restartingHandler: ((e: { payload: { id: string; serial: string; reason: string; embedded?: boolean } }) => void) | null = null;
let replacedHandler: ((e: { payload: string }) => void) | null = null;
let exitedHandler: ((e: { payload: SessionExited }) => void) | null = null;
let clipboardResultHandler:
  | ((e: { payload: { serial: string; dest?: string; error?: string } }) => void)
  | null = null;
let scrollStepHandler: ((e: { payload: { serial: string; delta: 1 | -1 } }) => void) | null = null;
let flexHomeHandler:
  | ((e: { payload: { sessionId: string; state: FlexHomeState } }) => void)
  | null = null;
const mockListSessions = vi.fn<() => Promise<SessionInfo[]>>();
const mockFlexHomeState = vi.fn<(sessionId: string) => Promise<FlexHomeState | null>>();
const mockInvoke = vi.fn(async (..._args: unknown[]) => ({}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => mockInvoke(...args),
  Channel: class {},
  convertFileSrc: (p: string) => p,
}));

const mockWin = {
  label: "mirror-test",
  destroy: vi.fn(() => Promise.resolve()),
  close: vi.fn(() => Promise.resolve()),
  minimize: vi.fn(() => Promise.resolve()),
  isMinimized: vi.fn(() => Promise.resolve(false)),
  toggleMaximize: vi.fn(() => Promise.resolve()),
  startDragging: vi.fn(() => Promise.resolve()),
  onCloseRequested: vi.fn(() => Promise.resolve(() => {})),
};

vi.mock("@tauri-apps/api/webviewWindow", () => ({
  // Like the real one: a new object at every call.
  getCurrentWebviewWindow: () => ({ ...mockWin }),
}));

vi.mock("@/lib/tauri", async (importOriginal) => {
  const orig = await importOriginal<typeof import("@/lib/tauri")>();
  return {
    ...orig,
    embedMirror: vi.fn(() => Promise.resolve()),
    resizeEmbeddedMirror: vi.fn(() => Promise.resolve()),
    toggleFlexOrientation: vi.fn(() => Promise.resolve("portrait")),
    pushClipboardImage: vi.fn(() => Promise.resolve()),
    stopMirror: vi.fn(() => Promise.resolve()),
    listSessions: () => mockListSessions(),
    onSessionStarted: vi.fn((cb: (e: { payload: SessionInfo }) => void) => {
      startedHandler = cb;
      return Promise.resolve(() => {});
    }),
    onSessionRestarting: vi.fn(
      (cb: (e: { payload: { id: string; serial: string; reason: string; embedded?: boolean } }) => void) => {
        restartingHandler = cb;
        return Promise.resolve(() => {});
      },
    ),
    onSessionReplaced: vi.fn((cb: (e: { payload: string }) => void) => {
      replacedHandler = cb;
      return Promise.resolve(() => {});
    }),
    onSessionExited: vi.fn((cb: (e: { payload: SessionExited }) => void) => {
      exitedHandler = cb;
      return Promise.resolve(() => {});
    }),
    onMirrorClipboardImageResult: vi.fn(
      (cb: (e: { payload: { serial: string; dest?: string; error?: string } }) => void) => {
        clipboardResultHandler = cb;
        return Promise.resolve(() => {});
      },
    ),
    onMirrorScrollStep: vi.fn(
      (cb: (e: { payload: { serial: string; delta: 1 | -1 } }) => void) => {
        scrollStepHandler = cb;
        return Promise.resolve(() => {});
      },
    ),
    flexHomeState: (sessionId: string) => mockFlexHomeState(sessionId),
    flexListTasks: vi.fn(() => Promise.resolve([])),
    flexSwitchTask: vi.fn(() => Promise.resolve()),
    flexCloseTask: vi.fn(() => Promise.resolve([])),
    flexGoHome: vi.fn(() => Promise.resolve()),
    flexAllApps: vi.fn(() => Promise.resolve("opened")),
    flexLoadSample: vi.fn(() =>
      Promise.resolve({
        cpuAppsPercent: null,
        cpuAnyleapPercent: null,
        cpuRestPercent: null,
        cpuTotalPercent: null,
        memAppsMb: null,
        memAnyleapMb: null,
        memRestMb: null,
        memFreeMb: null,
        memTotalMb: null,
        apps: [],
        anyleapCpuPercent: null,
        anyleapMemMb: null,
        batteryLevel: null,
        batteryStatus: null,
        batteryCurrentMa: null,
        temperatureC: null,
        thermalStatus: null,
        memoryWarning: false,
        topMemoryApp: null,
      }),
    ),
    setFlexLoadPanelOpen: vi.fn(() => Promise.resolve(false)),
    setFlexLoadPanelSize: vi.fn(() => Promise.resolve()),
    setFlexTaskbarHeight: vi.fn(() => Promise.resolve()),
    focusEmbeddedMirror: vi.fn(() => Promise.resolve()),
    onFlexHomeState: vi.fn(
      (cb: (e: { payload: { sessionId: string; state: FlexHomeState } }) => void) => {
        flexHomeHandler = cb;
        return Promise.resolve(() => {});
      },
    ),
    getScrollMultiplier: vi.fn(() => Promise.resolve(2.75)),
    setScrollFeel: vi.fn(() => Promise.resolve(null)),
    getCallActive: vi.fn(() => Promise.resolve(false)),
  };
});

vi.mock("@/services/phoneHubService", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/services/phoneHubService")>()),
  phoneListApps: vi.fn(() => Promise.resolve([])),
  phoneAppIcon: vi.fn(() => Promise.resolve(null)),
}));

describe("EmbeddedMirrorWindow", () => {
  let host: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    startedHandler = null;
    restartingHandler = null;
    replacedHandler = null;
    exitedHandler = null;
    clipboardResultHandler = null;
    scrollStepHandler = null;
    flexHomeHandler = null;
    mockFlexHomeState.mockReset();
    mockFlexHomeState.mockResolvedValue(null);
    mockInvoke.mockClear();
    mockWin.destroy.mockClear();
    mockWin.close.mockClear();
    vi.mocked(embedMirror).mockClear();
    vi.mocked(stopMirror).mockClear();
    mockWin.onCloseRequested.mockClear();
    useAppStore.setState({ modeDefaults: defaultModeDefaults(), sessions: [], sessionModes: {} });
    mockListSessions.mockReset();
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    // Stub ResizeObserver for JSDOM
    globalThis.ResizeObserver = class {
      observe() {}
      disconnect() {}
      unobserve() {}
    } as unknown as typeof ResizeObserver;
  });

  afterEach(() => {
    act(() => root.unmount());
    host.remove();
    useAppStore.getState().setSessions([]);
  });

  it("asks for the sessions once, not again with every render", async () => {
    // A new object per answer, as over IPC.
    mockListSessions.mockImplementation(async () => [
      { id: "sess-loop", serial: "dev-loop", pid: 100, started_at: 1, mode: "display" },
    ]);
    mockFlexHomeState.mockResolvedValue(null);

    await act(async () => {
      root.render(<EmbeddedMirrorWindow serial="dev-loop" initialMode="display" flexDisplay={true} />);
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 250));
    });
    // The window itself and its control bar.
    expect(mockListSessions.mock.calls.length).toBeLessThanOrEqual(2);
    expect(mockWin.onCloseRequested.mock.calls.length).toBeLessThanOrEqual(1);
  });

  it("shows Opening AnyFlex in the title bar and the problem strip outside the viewport", async () => {
    const baseSession: SessionInfo = {
      id: "sess-flex",
      serial: "dev-flex",
      pid: 100,
      started_at: 1,
      mode: "display",
    };
    mockListSessions.mockResolvedValue([baseSession]);
    mockFlexHomeState.mockResolvedValue("opening");

    await act(async () => {
      root.render(<EmbeddedMirrorWindow serial="dev-flex" initialMode="display" flexDisplay={true} />);
    });
    await vi.waitFor(() =>
      expect(host.textContent).toContain("Opening AnyFlex on the phone"),
    );
    const opening = Array.from(host.querySelectorAll('[role="status"]')).find(
      (el) => el.textContent === "Opening AnyFlex on the phone",
    );
    expect(opening).toBeTruthy();
    expect(host.querySelector("#mirror-viewport")?.contains(opening!)).toBe(false);
    expect(host.querySelector(".cursor-grab")?.contains(opening!)).toBe(true);

    await act(async () => {
      flexHomeHandler?.({
        payload: { sessionId: "sess-flex", state: "missingCompanion" },
      });
    });
    const alert = host.querySelector('[role="alert"]');
    expect(alert).not.toBeNull();
    expect(alert?.textContent).toContain("Get the Companion");
    expect(host.textContent).not.toContain("Opening AnyFlex on the phone");
    const viewport = host.querySelector("#mirror-viewport");
    expect(viewport?.contains(alert!)).toBe(false);
    expect(alert?.nextElementSibling?.querySelector("#mirror-viewport")).not.toBeNull();
    expect(host.querySelector('button[aria-label="Dismiss"]')).not.toBeNull();
  });

  it("Use Mirror instead starts Mirror with the mirror preset and flexDisplay off", async () => {
    const baseSession: SessionInfo = {
      id: "sess-flex",
      serial: "dev-flex",
      pid: 100,
      started_at: 1,
      mode: "display",
    };
    mockListSessions.mockResolvedValue([baseSession]);
    mockFlexHomeState.mockResolvedValue("refused");

    await act(async () => {
      root.render(<EmbeddedMirrorWindow serial="dev-flex" initialMode="display" flexDisplay={true} />);
    });
    const useMirror = await vi.waitFor(() => {
      const button = Array.from(host.querySelectorAll("button")).find(
        (b) => b.textContent === "Use Mirror instead",
      );
      expect(button).toBeTruthy();
      return button!;
    });
    await act(async () => useMirror.click());
    await vi.waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("start_mirror", expect.anything()),
    );
    const call = mockInvoke.mock.calls.find(([cmd]) => cmd === "start_mirror")!;
    const args = call[1] as {
      serial: string;
      preset: string;
      settings: { flexDisplay: boolean };
    };
    expect(args.serial).toBe("dev-flex");
    expect(args.preset).toBe("mirror");
    expect(args.settings.flexDisplay).toBe(false);
    expect(useAppStore.getState().currentMode).toBe("mirror");
  });

  it("ignores a stale Flex home answer after a newer event", async () => {
    let resolveLoad!: (value: FlexHomeState | null) => void;
    const load = new Promise<FlexHomeState | null>((res) => {
      resolveLoad = res;
    });
    const baseSession: SessionInfo = {
      id: "sess-stale",
      serial: "dev-stale",
      pid: 100,
      started_at: 1,
      mode: "display",
    };
    mockListSessions.mockResolvedValue([baseSession]);
    mockFlexHomeState.mockReturnValueOnce(load);

    await act(async () => {
      root.render(<EmbeddedMirrorWindow serial="dev-stale" initialMode="display" flexDisplay={true} />);
    });
    await vi.waitFor(() => expect(mockFlexHomeState).toHaveBeenCalledWith("sess-stale"));

    await act(async () => {
      flexHomeHandler?.({ payload: { sessionId: "sess-stale", state: "refused" } });
    });
    expect(host.textContent).toContain("Use Mirror instead");

    await act(async () => {
      resolveLoad("missingCompanion");
      await load;
    });
    expect(host.textContent).toContain("Use Mirror instead");
    expect(host.textContent).not.toContain("Get the Companion");
  });

  it("ignores a Flex home answer for a session that is no longer current", async () => {
    let resolveOld!: (value: FlexHomeState | null) => void;
    const oldLoad = new Promise<FlexHomeState | null>((res) => {
      resolveOld = res;
    });
    const first: SessionInfo = {
      id: "sess-first",
      serial: "dev-switch",
      pid: 100,
      started_at: 1,
      mode: "display",
    };
    mockListSessions.mockResolvedValue([first]);
    mockFlexHomeState.mockReturnValueOnce(oldLoad);

    await act(async () => {
      root.render(<EmbeddedMirrorWindow serial="dev-switch" initialMode="display" flexDisplay={true} />);
    });
    await vi.waitFor(() => expect(mockFlexHomeState).toHaveBeenCalledWith("sess-first"));

    await act(async () => {
      startedHandler?.({ payload: { ...first, id: "sess-second" } });
    });
    await vi.waitFor(() => expect(mockFlexHomeState).toHaveBeenCalledWith("sess-second"));

    await act(async () => {
      resolveOld("missingCompanion");
      await oldLoad;
    });
    expect(host.textContent).not.toContain("Get the Companion");
  });

  it("syncs active recording session into useAppStore and switches Flex orientation", async () => {
    const baseSession: SessionInfo = {
      id: "sess-1",
      serial: "dev-1",
      pid: 100,
      started_at: 1,
      mode: "display",
      recording_path: null,
    };
    mockListSessions.mockResolvedValue([baseSession]);

    await act(async () => {
      root.render(<EmbeddedMirrorWindow serial="dev-1" initialMode="display" flexDisplay={true} />);
    });

    expect(useAppStore.getState().sessions).toHaveLength(1);
    const switchBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Switch to portrait"]');
    expect(switchBtn).not.toBeNull();
    await act(async () => {
      switchBtn?.click();
    });
    expect(toggleFlexOrientation).toHaveBeenCalledWith("dev-1", "sess-1");
    expect(host.querySelector('button[aria-label="Record screen"]')).not.toBeNull();

    await act(async () => {
      replacedHandler?.({ payload: "sess-1" });
      startedHandler?.({
        payload: { ...baseSession, id: "sess-2", recording_path: "C:/Videos/rec.mp4" },
      });
    });

    expect(host.querySelector('button[aria-label="Stop recording"]')).not.toBeNull();

    await act(async () => {
      replacedHandler?.({ payload: "sess-2" });
      startedHandler?.({
        payload: { ...baseSession, id: "sess-3", recording_path: null },
      });
    });

    expect(host.querySelector('button[aria-label="Record screen"]')).not.toBeNull();
  });

  it("shows Rotate in Mirror mode (flexDisplay=false)", async () => {
    mockListSessions.mockResolvedValue([
      { id: "sess-3", serial: "dev-2", pid: 101, started_at: 1, mode: "display", recording_path: null },
    ]);

    await act(async () => {
      root.render(<EmbeddedMirrorWindow serial="dev-2" initialMode="display" flexDisplay={false} />);
    });

    expect(host.querySelector('button[aria-label="Rotate"]')).not.toBeNull();
  });

  it("shows toast when backend Ctrl+V image paste completes", async () => {
    mockListSessions.mockResolvedValue([
      { id: "sess-4", serial: "dev-3", pid: 102, started_at: 1, mode: "display", recording_path: null },
    ]);

    await act(async () => {
      root.render(<EmbeddedMirrorWindow serial="dev-3" initialMode="display" flexDisplay={false} />);
    });

    await act(async () => {
      clipboardResultHandler?.({
        payload: { serial: "dev-3", dest: "/sdcard/Download/paste_123.png" },
      });
    });

    expect(host.textContent).toContain("Image pushed to /sdcard/Download/paste_123.png");
  });

  it("shows Reconnecting status during in-place restart and ignores stale session exits", async () => {
    const sess1: SessionInfo = {
      id: "sess-old",
      serial: "dev-4",
      pid: 200,
      started_at: 1,
      mode: "display",
      recording_path: null,
    };
    const sess2: SessionInfo = {
      ...sess1,
      id: "sess-new",
      pid: 201,
      started_at: 2,
    };
    mockListSessions.mockResolvedValue([sess1]);

    await act(async () => {
      root.render(<EmbeddedMirrorWindow serial="dev-4" initialMode="display" flexDisplay={true} />);
    });

    await act(async () => {
      restartingHandler?.({ payload: { id: "sess-old", serial: "dev-4", reason: "flex-idle" } });
    });
    expect(host.textContent).toContain("Reconnecting…");

    await act(async () => {
      replacedHandler?.({ payload: "sess-old" });
      startedHandler?.({ payload: sess2 });
    });
    expect(host.textContent).not.toContain("Reconnecting…");
    expect(embedMirror).toHaveBeenCalledWith("mirror-test", "dev-4");

    // A delayed session-exited from the old session must not destroy the active wrapper window.
    await act(async () => {
      exitedHandler?.({
        payload: { id: "sess-old", serial: "dev-4", code: 0, signal: null, last_error: "", stderr: "" },
      });
    });
    expect(mockWin.destroy).not.toHaveBeenCalled();

    // Even if a replacement session exists on the backend while local state hasn't caught up,
    // an older session-exited must not destroy the mirror window.
    mockListSessions.mockResolvedValue([sess2]);
    await act(async () => {
      exitedHandler?.({
        payload: { id: "sess-older", serial: "dev-4", code: 0, signal: null, last_error: "", stderr: "" },
      });
    });
    expect(mockWin.destroy).not.toHaveBeenCalled();
  });

  it("shows Scroll button in display mode, hides it in camera, and steps speed on Ctrl+Alt+-/+", async () => {
    mockListSessions.mockResolvedValue([
      { id: "sess-5", serial: "dev-5", pid: 300, started_at: 1, mode: "display", recording_path: null },
    ]);

    await act(async () => {
      root.render(
        <EmbeddedMirrorWindow serial="dev-5" initialMode="display" flexDisplay={true} displayMode="flex" />,
      );
    });

    expect(host.querySelector('button[aria-label="Scroll"]')).not.toBeNull();

    // Backend mirror-scroll-step event (Ctrl+Alt+- while scrcpy focused) steps Auto (2.75x) -> 2.5x
    await act(async () => {
      scrollStepHandler?.({ payload: { serial: "dev-5", delta: -1 } });
    });
    expect(useAppStore.getState().modeDefaults.flex.scroll.speed).toBe(2.5);
    expect(host.textContent).toContain("Scroll speed 2.5x · Flex");

    // Keyboard Ctrl+Alt+= while webview focused steps 2.5x -> 2.75x
    await act(async () => {
      window.dispatchEvent(
        new KeyboardEvent("keydown", { key: "=", code: "Equal", ctrlKey: true, altKey: true, bubbles: true }),
      );
    });
    expect(useAppStore.getState().modeDefaults.flex.scroll.speed).toBe(2.75);
    expect(host.textContent).toContain("Scroll speed 2.75x · Flex");
  });

  it("stops only the session it shows, never an app's own window of the same phone", async () => {
    const mirrored: SessionInfo = {
      id: "sess-mirror",
      serial: "dev-7",
      pid: 400,
      started_at: 1,
      mode: "display",
      recording_path: null,
      embedded: true,
    };
    const app: SessionInfo = { ...mirrored, id: "sess-app", pid: 401, embedded: false };
    mockListSessions.mockResolvedValue([app, mirrored]);
    await act(async () => {
      root.render(<EmbeddedMirrorWindow serial="dev-7" initialMode="display" flexDisplay={false} />);
    });
    // The app's window restarting and starting again is none of this window's business.
    await act(async () => {
      restartingHandler?.({ payload: { id: "sess-app", serial: "dev-7", reason: "screen-off" } });
      startedHandler?.({ payload: { ...app, id: "sess-app-2" } });
    });
    expect(host.textContent).not.toContain("Reconnecting");
    const close = () => host.querySelector<HTMLButtonElement>('button[aria-label="Close"]')!;
    await act(async () => close().click());
    expect(vi.mocked(stopMirror).mock.calls).toEqual([["sess-mirror"]]);

    // The mirroring is gone already: nothing is left to stop.
    vi.mocked(stopMirror).mockClear();
    mockListSessions.mockResolvedValue([app]);
    const registered = vi.mocked(mockWin.onCloseRequested).mock.calls;
    const onClose = registered[registered.length - 1] as unknown as [
      (e: { preventDefault: () => void }) => Promise<void>,
    ];
    await act(async () => onClose[0]({ preventDefault: () => {} }));
    expect(stopMirror).not.toHaveBeenCalled();
  });

  it("is not left reconnecting by an app's own restart before its session is known", async () => {
    mockListSessions.mockReturnValue(new Promise(() => {}));
    await act(async () => {
      root.render(<EmbeddedMirrorWindow serial="dev-8" initialMode="display" flexDisplay={false} />);
    });
    await act(async () => {
      restartingHandler?.({
        payload: { id: "sess-app", serial: "dev-8", reason: "screen-off", embedded: false },
      });
    });
    expect(host.textContent).not.toContain("Reconnecting");
    // Its own restart in that first moment does say so.
    await act(async () => {
      restartingHandler?.({
        payload: { id: "sess-own", serial: "dev-8", reason: "screen-off", embedded: true },
      });
    });
    expect(host.textContent).toContain("Reconnecting");
  });

  it("hides Scroll button in Camera mode", async () => {
    mockListSessions.mockResolvedValue([
      { id: "sess-6", serial: "dev-cam", pid: 301, started_at: 1, mode: "camera", recording_path: null },
    ]);

    await act(async () => {
      root.render(
        <EmbeddedMirrorWindow serial="dev-cam" initialMode="camera" flexDisplay={false} />,
      );
    });
    expect(host.querySelector('button[aria-label="Scroll"]')).toBeNull();
    expect(host.querySelector('nav[aria-label="Flex taskbar"]')).toBeNull();
  });

  it("shows taskbar in Flex only and keeps an app entry when closing is refused", async () => {
    const tauri = await import("@/lib/tauri");
    const listTasksMock = vi.mocked(tauri.flexListTasks);
    const closeTaskMock = vi.mocked(tauri.flexCloseTask);
    listTasksMock.mockResolvedValue([{ task: 12, package: "com.example.docs", front: true }]);
    closeTaskMock.mockRejectedValueOnce("The app did not close.");

    mockListSessions.mockResolvedValue([
      { id: "sess-tb", serial: "dev-tb", pid: 302, started_at: 1, mode: "display", recording_path: null },
    ]);

    await act(async () => {
      root.render(
        <EmbeddedMirrorWindow serial="dev-tb" initialMode="display" flexDisplay={true} displayMode="flex" />,
      );
    });

    await vi.waitFor(() => {
      expect(host.querySelector('button[aria-label="Close Docs"]')).not.toBeNull();
    });
    await act(async () => {
      host.querySelector<HTMLButtonElement>('button[aria-label="Close Docs"]')!.click();
    });
    await vi.waitFor(() => {
      expect(host.querySelector('[role="alert"]')?.textContent).toContain("The app did not close.");
    });
    // Entry stays and alert is outside the native viewport.
    expect(host.querySelector('button[aria-label="Docs"]')).not.toBeNull();
    expect(host.querySelector("#mirror-viewport")?.contains(host.querySelector('[role="alert"]'))).toBe(false);

    // Turning Show taskbar off hides both taskbar and load panel.
    await act(async () => {
      useAppStore.getState().updateMode("flex", { showTaskbar: false });
    });
    expect(host.querySelector('nav[aria-label="Flex taskbar"]')).toBeNull();
  });

  it("keeps the last load sample when opening the panel and ignores stale task reads after switch", async () => {
    const tauri = await import("@/lib/tauri");
    const listTasksMock = vi.mocked(tauri.flexListTasks);
    const loadMock = vi.mocked(tauri.flexLoadSample);
    const focusMock = vi.mocked(tauri.focusEmbeddedMirror);
    listTasksMock.mockReset();
    loadMock.mockReset();
    focusMock.mockClear();

    const sample = {
      cpuAppsPercent: 10,
      cpuAnyleapPercent: 4,
      cpuRestPercent: 20,
      cpuTotalPercent: 34,
      memAppsMb: 500,
      memAnyleapMb: 250,
      memRestMb: 3000,
      memFreeMb: 3000,
      memTotalMb: 6750,
      apps: [{ package: "com.example.docs", cpuPercent: 10, memMb: 500 }],
      anyleapCpuPercent: 4,
      anyleapMemMb: 250,
      batteryLevel: 70,
      batteryStatus: "charging",
      batteryCurrentMa: 1500,
      temperatureC: 35,
      thermalStatus: "normal",
      memoryWarning: false,
      topMemoryApp: "com.example.docs",
    };

    let releaseSecondLoad!: (v: typeof sample) => void;
    loadMock
      .mockResolvedValueOnce(sample)
      .mockImplementationOnce(() => new Promise((res) => { releaseSecondLoad = res; }));

    let resolveStaleList!: (v: Array<{ task: number; package: string; front: boolean }>) => void;
    let staleStarted = false;
    listTasksMock
      .mockResolvedValueOnce([
        { task: 1, package: "com.example.docs", front: true },
        { task: 2, package: "com.example.mail", front: false },
      ])
      .mockImplementationOnce(() => {
        staleStarted = true;
        return new Promise((res) => { resolveStaleList = res; });
      })
      .mockResolvedValueOnce([
        { task: 1, package: "com.example.docs", front: false },
        { task: 2, package: "com.example.mail", front: true },
      ]);

    mockListSessions.mockResolvedValue([
      { id: "sess-r2", serial: "dev-r2", pid: 400, started_at: 1, mode: "display", recording_path: null },
    ]);

    await act(async () => {
      root.render(
        <EmbeddedMirrorWindow serial="dev-r2" initialMode="display" flexDisplay={true} displayMode="flex" />,
      );
    });

    await vi.waitFor(() => {
      expect(host.textContent).toContain("14%");
      expect(host.querySelector('button[aria-label="Mail"]')).not.toBeNull();
    });

    // Open the panel: sample stays visible immediately (never cleared to "–").
    const meter = host.querySelector<HTMLButtonElement>('button[title="Load of Flex on the phone"]')!;
    await act(async () => {
      meter.click();
    });
    expect(host.querySelector('aside[aria-label="Phone load"]')?.textContent).toContain("70%, charging");
    expect(host.querySelector('aside[aria-label="Phone load"]')?.textContent).not.toContain("using 1500 mA");
    if (typeof releaseSecondLoad === "function") {
      await act(async () => {
        releaseSecondLoad(sample);
      });
    }

    // Wait for the next background poll to start (returns a delayed stale snapshot).
    await vi.waitFor(() => {
      expect(staleStarted).toBe(true);
    }, { timeout: 2500 });

    // Click Mail with mouse (detail=1) -> focuses mirror, bumps epoch, forces fresh read.
    await act(async () => {
      host
        .querySelector<HTMLButtonElement>('button[aria-label="Mail"]')!
        .dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 }));
    });
    await vi.waitFor(() => {
      expect(focusMock).toHaveBeenCalledTimes(1);
      expect(host.querySelector('button[aria-label="Mail"]')?.getAttribute("aria-current")).toBe("true");
    });

    // Stale read from before the switch resolves last and must be ignored.
    await act(async () => {
      resolveStaleList([
        { task: 1, package: "com.example.docs", front: true },
        { task: 2, package: "com.example.mail", front: false },
      ]);
    });
    expect(host.querySelector('button[aria-label="Mail"]')?.getAttribute("aria-current")).toBe("true");
  });

  it("keeps reading the open apps after a close that ran while a read was in flight", async () => {
    const tauri = await import("@/lib/tauri");
    const listTasksMock = vi.mocked(tauri.flexListTasks);
    listTasksMock.mockReset();
    const docs = { task: 1, package: "com.example.docs", front: true };
    const mail = { task: 2, package: "com.example.mail", front: false };
    let endOldRead!: (v: Array<typeof docs>) => void;
    let oldReadStarted = false;
    listTasksMock
      .mockResolvedValueOnce([docs, mail])
      .mockImplementationOnce(() => {
        oldReadStarted = true;
        return new Promise((res) => { endOldRead = res; });
      })
      .mockResolvedValue([mail, { task: 3, package: "com.example.maps", front: true }]);
    vi.mocked(tauri.flexCloseTask).mockResolvedValueOnce([mail]);
    mockListSessions.mockResolvedValue([
      { id: "sess-cl", serial: "dev-cl", pid: 401, started_at: 1, mode: "display", recording_path: null },
    ]);

    await act(async () => {
      root.render(
        <EmbeddedMirrorWindow serial="dev-cl" initialMode="display" flexDisplay={true} displayMode="flex" />,
      );
    });
    await vi.waitFor(() => expect(oldReadStarted).toBe(true), { timeout: 2500 });
    await act(async () => {
      host.querySelector<HTMLButtonElement>('button[aria-label="Close Docs"]')!.click();
    });
    await act(async () => endOldRead([docs, mail]));
    expect(host.querySelector('button[aria-label="Docs"]')).toBeNull();
    await vi.waitFor(() => {
      expect(host.querySelector('button[aria-label="Maps"]')).not.toBeNull();
    }, { timeout: 2500 });
  });

  it("shows no error from a session that restarted away while its command ran", async () => {
    const tauri = await import("@/lib/tauri");
    const listTasksMock = vi.mocked(tauri.flexListTasks);
    listTasksMock.mockReset();
    listTasksMock.mockResolvedValue([{ task: 1, package: "com.example.docs", front: false }]);
    let failSwitch!: (reason: string) => void;
    vi.mocked(tauri.flexSwitchTask).mockImplementationOnce(
      () => new Promise((_, reject) => { failSwitch = reject; }),
    );
    mockListSessions.mockResolvedValue([
      { id: "sess-old", serial: "dev-gone", pid: 500, started_at: 1, mode: "display", recording_path: null },
    ]);

    await act(async () => {
      root.render(
        <EmbeddedMirrorWindow serial="dev-gone" initialMode="display" flexDisplay={true} displayMode="flex" />,
      );
    });
    await vi.waitFor(() => expect(host.querySelector('button[aria-label="Docs"]')).not.toBeNull());
    await act(async () => {
      host.querySelector<HTMLButtonElement>('button[aria-label="Docs"]')!.click();
    });
    listTasksMock.mockResolvedValue([]);
    await act(async () => {
      void startedHandler!({
        payload: { id: "sess-new", serial: "dev-gone", pid: 501, started_at: 2, mode: "display" },
      });
    });
    // The old session's apps are gone with it, and so is what it says late.
    await vi.waitFor(() => expect(host.querySelector('button[aria-label="Docs"]')).toBeNull());
    await act(async () => failSwitch("This Flex session is no longer running."));
    expect(host.querySelector('[role="alert"]')).toBeNull();
  });

  it("asks again, after a pause, for an app icon that was not available", async () => {
    const tauri = await import("@/lib/tauri");
    const hub = await import("@/services/phoneHubService");
    const icon = vi.mocked(hub.phoneAppIcon);
    icon.mockReset();
    icon.mockResolvedValueOnce(null).mockResolvedValue("data:image/png;base64,AA==");
    vi.mocked(tauri.flexListTasks).mockReset();
    vi.mocked(tauri.flexListTasks).mockImplementation(async () => [
      { task: 1, package: "com.example.iconless", front: true },
    ]);
    mockListSessions.mockResolvedValue([
      { id: "sess-ic", serial: "dev-ic", pid: 600, started_at: 1, mode: "display", recording_path: null },
    ]);
    let time = 1_000_000;
    const clock = vi.spyOn(Date, "now").mockImplementation(() => time);
    try {
      await act(async () => {
        root.render(
          <EmbeddedMirrorWindow serial="dev-ic" initialMode="display" flexDisplay={true} displayMode="flex" />,
        );
      });
      await act(async () => {
        await new Promise((r) => setTimeout(r, 1700));
      });
      // Several reads of the list, one attempt: the pause holds.
      expect(icon).toHaveBeenCalledTimes(1);
      expect(host.querySelector('button[aria-label="Iconless"] img')).toBeNull();

      time += 30_000;
      await vi.waitFor(
        () => expect(host.querySelector('button[aria-label="Iconless"] img')).not.toBeNull(),
        { timeout: 2500 },
      );
    } finally {
      clock.mockRestore();
    }
  }, 10_000);
});
