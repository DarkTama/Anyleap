import { useCallback, useEffect, useRef, useState } from "react";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { listen } from "@tauri-apps/api/event";
import { Camera, Minus, Square, X, GripHorizontal } from "lucide-react";
import {
  embedMirror,
  resizeEmbeddedMirror,
  pushClipboardImage,
  stopMirror,
  listSessions,
  getScrollMultiplier,
  onSessionStarted,
  onSessionRestarting,
  onSessionReplaced,
  onSessionExited,
  onMirrorClipboardImageResult,
  onMirrorScrollStep,
  flexHomeState,
  onFlexHomeState,
  flexListTasks,
  flexSwitchTask,
  flexCloseTask,
  flexGoHome,
  flexAllApps,
  flexLoadSample,
  setFlexLoadPanelOpen,
  setFlexLoadPanelSize,
  setFlexTaskbarHeight,
  focusEmbeddedMirror,
  startMirror,
} from "@/lib/tauri";
import { phoneListApps } from "@/services/phoneHubService";
import { appIcons as iconLoader } from "./phone/useAppIcon";
import { ControlBar, type ControlBarNotice } from "./ControlBar";
import { FlexHomeNotice } from "./FlexHomeNotice";
import { FlexTaskbar, FLEX_COMPACT_WIDTH, FLEX_TASKBAR_HEIGHT } from "./FlexTaskbar";
import {
  FlexLoadMeterButton,
  FlexLoadPanel,
  FLEX_LOAD_PANEL_WIDTH,
} from "./FlexLoadPanel";
import { createLoadPoller } from "@/lib/flexLoad";
import { onSide } from "@/lib/sessionChoice";
import { MODE_TAB_LABELS } from "./settings/ModeTabs";
import { logActivity } from "@/stores/activityStore";
import { DEFAULT_CONTROL_CONFIG, loadControlConfig, type ControlConfig } from "@/lib/controlConfig";
import { createEmbedResizeScheduler } from "@/lib/embedResize";
import { editMode, openPhoneTab } from "@/lib/modeActions";
import {
  formatScrollMultiplier,
  resolveLaunchSettings,
  stepScrollSpeed,
  type DisplayMode,
  type ModeDefaultsV2,
} from "@/lib/modeSettings";
import { loadModeDefaults } from "@/lib/persist";
import { useAppStore } from "@/store/useAppStore";
import type {
  FlexHomeState,
  FlexLoadSample,
  FlexTask,
  SessionInfo,
  SessionMode,
} from "@/lib/types";

/** How long a missing app icon waits before it is asked for again. */
const ICON_RETRY_MS = 30_000;

export function EmbeddedMirrorWindow({
  serial,
  initialMode = "display",
  flexDisplay = false,
  displayMode,
}: {
  serial: string;
  initialMode?: SessionMode;
  flexDisplay?: boolean;
  displayMode?: DisplayMode;
}) {
  const containerRef = useRef<HTMLDivElement>(null);
  const rootRef = useRef<HTMLDivElement>(null);
  const [config, setConfig] = useState<ControlConfig>(DEFAULT_CONTROL_CONFIG);
  const [toast, setToast] = useState<string | null>(null);
  const toastTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [notice, setNotice] = useState<ControlBarNotice | null>(null);
  const [taskbarError, setTaskbarError] = useState<string | null>(null);
  const [tasks, setTasks] = useState<FlexTask[]>([]);
  const [appLabels, setAppLabels] = useState<Record<string, string>>({});
  const [appIcons, setAppIcons] = useState<Record<string, string | null>>({});
  const iconAskedAtRef = useRef(new Map<string, number>());
  const tasksInFlightRef = useRef<symbol | null>(null);
  const tasksEpochRef = useRef(0);
  const wakeLoadPollRef = useRef<(() => void) | null>(null);
  const [narrowWindow, setNarrowWindow] = useState(false);
  const [loadPanelOpen, setLoadPanelOpen] = useState(false);
  const loadPanelOpenRef = useRef(false);
  loadPanelOpenRef.current = loadPanelOpen;
  const [loadSample, setLoadSample] = useState<FlexLoadSample | null>(null);
  const minimizedRef = useRef(false);
  const showTaskbarSetting = useAppStore((s) => s.modeDefaults.flex.showTaskbar ?? true);
  const [session, setSession] = useState<SessionInfo | null>(null);
  const sessionRef = useRef<SessionInfo | null>(null);
  sessionRef.current = session;
  const latestSessionIdRef = useRef<string | null>(null);
  const flexHomeSeqRef = useRef(0);
  const [reconnecting, setReconnecting] = useState(false);
  const [flexHome, setFlexHome] = useState<FlexHomeState | null>(null);
  const [mode, setMode] = useState<SessionMode>(initialMode);
  const activeDisplayMode: DisplayMode = displayMode ?? (flexDisplay ? "flex" : "mirror");
  const isFlexWindow = activeDisplayMode === "flex" && mode !== "camera";
  const showTaskbar = isFlexWindow && showTaskbarSetting;
  const [isLandscape, setIsLandscape] = useState(true);
  // Kept: every call makes a new object, and effects that depend on it would run again
  // with every render, without end.
  const [win] = useState(getCurrentWebviewWindow);

  const showToast = useCallback((msg: string, durationMs = 3000) => {
    setToast(msg);
    if (toastTimerRef.current) clearTimeout(toastTimerRef.current);
    toastTimerRef.current = setTimeout(() => setToast(null), durationMs);
  }, []);

  const loadFlexHome = useCallback(async (sessionId: string) => {
    const seq = ++flexHomeSeqRef.current;
    const state = await flexHomeState(sessionId).catch(() => null);
    const currentId = latestSessionIdRef.current ?? sessionRef.current?.id;
    if (seq !== flexHomeSeqRef.current || sessionId !== currentId) return;
    setFlexHome(state ?? null);
  }, []);

  const refreshTasks = useCallback(async (sessionId: string, force = false) => {
    if (!force && tasksInFlightRef.current) return;
    const epoch = force ? ++tasksEpochRef.current : tasksEpochRef.current;
    const read = Symbol();
    tasksInFlightRef.current = read;
    try {
      const next = await flexListTasks(sessionId);
      const currentId = latestSessionIdRef.current ?? sessionRef.current?.id;
      if (epoch === tasksEpochRef.current && sessionId === currentId && Array.isArray(next)) {
        setTasks(next);
      }
    } catch {
      // Keep the last confirmed task list on transient read failure.
    } finally {
      // By the read, not the epoch: a command raises the epoch, and this must still be cleared.
      if (tasksInFlightRef.current === read) {
        tasksInFlightRef.current = null;
      }
    }
  }, []);

  // Track narrow width for compact taskbar mode.
  useEffect(() => {
    const el = rootRef.current;
    if (!el) return;
    const check = () => setNarrowWindow(el.getBoundingClientRect().width <= FLEX_COMPACT_WIDTH);
    check();
    const ro = new ResizeObserver(check);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // Load app labels once per serial for the Flex taskbar.
  useEffect(() => {
    if (!isFlexWindow) return;
    let active = true;
    if (typeof phoneListApps !== "function") return;
    Promise.resolve(phoneListApps(serial))
      .then((apps) => {
        if (!active || !Array.isArray(apps)) return;
        const map: Record<string, string> = {};
        for (const a of apps) map[a.package] = a.label;
        setAppLabels(map);
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [isFlexWindow, serial]);

  // Lazily fetch icons for packages shown on the Flex taskbar. Every read of the
  // list comes through here, which is what asks again for a missing one.
  useEffect(() => {
    if (!isFlexWindow) return;
    for (const { package: pkg } of tasks) {
      const asked = iconAskedAtRef.current.get(pkg);
      if (asked !== undefined && Date.now() - asked < ICON_RETRY_MS) continue;
      iconAskedAtRef.current.set(pkg, Date.now());
      void iconLoader.load(serial, pkg).then((url) => {
        if (!url) return;
        setAppIcons((prev) => (prev[pkg] === url ? prev : { ...prev, [pkg]: url }));
      });
    }
  }, [isFlexWindow, serial, tasks]);

  // Keep the backend informed of the taskbar height for orientation calculations.
  useEffect(() => {
    if (typeof setFlexTaskbarHeight !== "function") return;
    void setFlexTaskbarHeight(win.label, showTaskbar ? FLEX_TASKBAR_HEIGHT : 0).catch(() => {});
  }, [win.label, showTaskbar]);

  // If the user turns Show taskbar off while the panel is open, close it and give width back.
  useEffect(() => {
    if (!showTaskbar && loadPanelOpenRef.current) {
      setLoadPanelOpen(false);
      if (typeof setFlexLoadPanelOpen === "function") {
        void setFlexLoadPanelOpen(win.label, false, FLEX_LOAD_PANEL_WIDTH).catch(() => {});
      }
    }
  }, [showTaskbar, win.label]);

  const toggleLoadPanel = useCallback(async () => {
    const next = !loadPanelOpenRef.current;
    if (next) {
      // Grow the window first so the picture keeps its size when the screen has room.
      if (typeof setFlexLoadPanelOpen === "function") {
        await setFlexLoadPanelOpen(win.label, true, FLEX_LOAD_PANEL_WIDTH).catch(() => false);
      }
      setLoadPanelOpen(true);
      wakeLoadPollRef.current?.();
    } else {
      setLoadPanelOpen(false);
      if (typeof setFlexLoadPanelOpen === "function") {
        await setFlexLoadPanelOpen(win.label, false, FLEX_LOAD_PANEL_WIDTH).catch(() => false);
      }
      wakeLoadPollRef.current?.();
    }
  }, [win.label]);

  const closeLoadPanel = useCallback(() => {
    if (!loadPanelOpenRef.current) return;
    setLoadPanelOpen(false);
    if (typeof setFlexLoadPanelOpen === "function") {
      void setFlexLoadPanelOpen(win.label, false, FLEX_LOAD_PANEL_WIDTH).catch(() => false);
    }
    wakeLoadPollRef.current?.();
  }, [win.label]);

  const reportPanelSize = useCallback(
    (widthPx: number, heightPx: number) => {
      if (typeof setFlexLoadPanelSize !== "function") return;
      void setFlexLoadPanelSize(win.label, widthPx, heightPx).catch(() => {});
    },
    [win.label],
  );

  // One poller per session: opening or closing the panel keeps the last sample
  // and only changes the pacing timer so readings never overlap.
  useEffect(() => {
    setLoadSample(null);
    if (!showTaskbar || !session?.id || typeof flexLoadSample !== "function") {
      wakeLoadPollRef.current = null;
      return;
    }
    const sid = session.id;
    let active = true;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const poller = createLoadPoller({
      getSnapshot: () => ({
        panelOpen: loadPanelOpenRef.current,
        hidden: document.hidden,
        minimized: minimizedRef.current,
      }),
      readLoad: (includeMemory) => flexLoadSample(sid, includeMemory),
      onSample: (sample) => {
        if (!active) return;
        const currentId = latestSessionIdRef.current ?? sessionRef.current?.id;
        if (sid === currentId) setLoadSample(sample);
      },
    });
    const schedule = () => {
      if (!active) return;
      if (timer) clearTimeout(timer);
      timer = setTimeout(() => {
        if (!active) return;
        void poller.tick(false).finally(schedule);
      }, poller.delayMs());
    };
    wakeLoadPollRef.current = () => {
      if (!active) return;
      if (timer) clearTimeout(timer);
      void poller.tick(false).finally(schedule);
    };
    void poller.tick(true).finally(schedule);
    return () => {
      active = false;
      wakeLoadPollRef.current = null;
      if (timer) clearTimeout(timer);
    };
  }, [showTaskbar, session?.id]);

  // Reset and poll the open apps list for the active Flex session.
  useEffect(() => {
    setTasks([]);
    setTaskbarError(null);
    if (!showTaskbar || !session?.id || typeof flexListTasks !== "function") return;
    const sid = session.id;
    let active = true;
    const poll = () => {
      if (!active || minimizedRef.current || document.hidden) return;
      void refreshTasks(sid);
    };
    poll();
    const timer = setInterval(() => {
      poll();
    }, 1500);
    return () => {
      active = false;
      clearInterval(timer);
    };
  }, [showTaskbar, session?.id, refreshTasks]);

  const focusPictureIfMouse = useCallback((fromMouse: boolean) => {
    if (!fromMouse || typeof focusEmbeddedMirror !== "function") return;
    void focusEmbeddedMirror().catch(() => {});
  }, []);

  // A command that fails after its session is gone has nothing to say here.
  const reportTaskbarError = useCallback((sessionId: string, err: unknown) => {
    const currentId = latestSessionIdRef.current ?? sessionRef.current?.id;
    if (sessionId === currentId) setTaskbarError(String(err));
  }, []);

  const handleTaskHome = useCallback(
    async (fromMouse: boolean) => {
      const sid = sessionRef.current?.id;
      if (!sid) return;
      setTaskbarError(null);
      tasksEpochRef.current += 1;
      try {
        await flexGoHome(sid);
        focusPictureIfMouse(fromMouse);
        await refreshTasks(sid, true);
      } catch (err) {
        reportTaskbarError(sid, err);
      }
    },
    [refreshTasks, focusPictureIfMouse, reportTaskbarError],
  );

  const handleTaskAllApps = useCallback(
    async (fromMouse: boolean) => {
      const sid = sessionRef.current?.id;
      if (!sid) return;
      setTaskbarError(null);
      tasksEpochRef.current += 1;
      try {
        const outcome = await flexAllApps(sid);
        if (outcome === "openPhoneApps") {
          openPhoneTab(serial, "apps");
        } else {
          focusPictureIfMouse(fromMouse);
        }
        await refreshTasks(sid, true);
      } catch (err) {
        reportTaskbarError(sid, err);
      }
    },
    [serial, refreshTasks, focusPictureIfMouse, reportTaskbarError],
  );

  const handleTaskSwitch = useCallback(
    async (task: number, fromMouse: boolean) => {
      const sid = sessionRef.current?.id;
      if (!sid) return;
      setTaskbarError(null);
      tasksEpochRef.current += 1;
      try {
        await flexSwitchTask(sid, task);
        focusPictureIfMouse(fromMouse);
        await refreshTasks(sid, true);
      } catch (err) {
        reportTaskbarError(sid, err);
        await refreshTasks(sid, true);
      }
    },
    [refreshTasks, focusPictureIfMouse, reportTaskbarError],
  );

  const handleTaskClose = useCallback(
    async (task: number) => {
      const sid = sessionRef.current?.id;
      if (!sid) return;
      setTaskbarError(null);
      const epoch = ++tasksEpochRef.current;
      try {
        // Never remove optimistically: only replace after the phone confirms it is gone.
        const updated = await flexCloseTask(sid, task);
        const currentId = latestSessionIdRef.current ?? sessionRef.current?.id;
        if (epoch === tasksEpochRef.current && sid === currentId && Array.isArray(updated)) {
          setTasks(updated);
        }
      } catch (err) {
        reportTaskbarError(sid, err);
        await refreshTasks(sid, true);
      }
    },
    [refreshTasks, reportTaskbarError],
  );

  const useMirrorInstead = useCallback(() => {
    const store = useAppStore.getState();
    store.setCurrentMode("mirror");
    const settings = resolveLaunchSettings("mirror", store.modeDefaults);
    void startMirror(serial, settings).catch((err) => showToast(String(err), 4000));
  }, [serial, showToast]);

  // A session of this phone that lives elsewhere, as an app in its own window, is not this
  // window's to show or stop.
  const shownHere = useCallback(
    (s: SessionInfo) => s.serial === serial && onSide(s, "embedded"),
    [serial],
  );

  useEffect(() => {
    return () => {
      if (toastTimerRef.current) clearTimeout(toastTimerRef.current);
    };
  }, []);

  useEffect(() => {
    if (!notice) return;
    const id = setTimeout(() => setNotice(null), 8000);
    return () => clearTimeout(id);
  }, [notice]);

  useEffect(() => {
    loadControlConfig().then(setConfig).catch(() => {});
    loadModeDefaults()
      .then((m) => useAppStore.getState().setModeDefaults(m.modeDefaults, m.notice))
      .catch(() => {});
    const unControl = listen<ControlConfig>("control-config", (e) => {
      if (e.payload) setConfig(e.payload);
    }).catch(() => () => {});
    const unModeDefaults = listen<ModeDefaultsV2>("mode-defaults", (e) => {
      if (e.payload) useAppStore.getState().setModeDefaults(e.payload);
    }).catch(() => () => {});
    return () => {
      void unControl.then((fn) => fn()).catch(() => {});
      void unModeDefaults.then((fn) => fn()).catch(() => {});
    };
  }, []);

  useEffect(() => {
    let active = true;
    const checkSession = async () => {
      for (let attempt = 0; attempt < 8 && active; attempt++) {
        try {
          const sessions = await listSessions();
          if (!active) return;
          const found = sessions.find(shownHere);
          if (found) {
            setSession(found);
            latestSessionIdRef.current = found.id;
            const st = useAppStore.getState();
            st.setSessions(sessions);
            st.setCurrentMode(activeDisplayMode);
            st.upsertSession(found, found.mode === "camera" ? "camera" : activeDisplayMode);
            if (found.mode) setMode(found.mode as SessionMode);
            void loadFlexHome(found.id);
            return;
          }
        } catch (_) {}
        await new Promise((r) => setTimeout(r, 400));
      }
      if (active) {
        // No active session after 3.2s of polling -> session failed or was not found
        win.destroy().catch(() => win.close().catch(() => {}));
      }
    };
    checkSession();

    return () => {
      active = false;
    };
  }, [serial, win, shownHere, loadFlexHome]);

  useEffect(() => {
    let mounted = true;
    const unlistenPromise = onSessionExited(async (e) => {
      useAppStore.getState().removeSession(e.payload.id);
      const currentId = latestSessionIdRef.current ?? sessionRef.current?.id;
      if (e.payload.id && currentId && e.payload.id !== currentId) {
        return;
      }
      const activeSessions = await listSessions().catch(() => []);
      if (!mounted) return;
      if (activeSessions.some((s) => shownHere(s) && s.id !== e.payload.id)) {
        return;
      }
      setReconnecting(false);
      if (e.payload.serial === serial || currentId === e.payload.id) {
        await win.destroy().catch(() => win.close().catch(() => {}));
      } else if (!activeSessions.some(shownHere)) {
        await win.destroy().catch(() => win.close().catch(() => {}));
      }
    });

    const unlistenRestartingPromise = onSessionRestarting((e) => {
      if (e.payload.serial !== serial || !mounted) return;
      // An app's own window restarting is none of this one's business.
      if (e.payload.embedded === false) return;
      if (latestSessionIdRef.current && e.payload.id !== latestSessionIdRef.current) return;
      setReconnecting(true);
    });

    const unlistenStartedPromise = onSessionStarted(async (e) => {
      if (!shownHere(e.payload) || !mounted) return;
      latestSessionIdRef.current = e.payload.id;
      setSession(e.payload);
      useAppStore
        .getState()
        .upsertSession(e.payload, e.payload.mode === "camera" ? "camera" : activeDisplayMode);
      if (e.payload.mode) setMode(e.payload.mode as SessionMode);
      void loadFlexHome(e.payload.id);
      // Re-embed when the session restarts in-place (e.g. Flex idle recovery or recording toggle).
      for (let attempt = 0; attempt < 12; attempt++) {
        if (!mounted || latestSessionIdRef.current !== e.payload.id) return;
        try {
          await embedMirror(win.label, serial);
          if (containerRef.current) {
            const rect = containerRef.current.getBoundingClientRect();
            const scale = window.devicePixelRatio || 1;
            const w = Math.round(rect.width * scale);
            const h = Math.round(rect.height * scale);
            const x = Math.round(rect.left * scale);
            const y = Math.round(rect.top * scale);
            if (w > 0 && h > 0) {
              setIsLandscape(w >= h);
              await resizeEmbeddedMirror(win.label, serial, w, h, x, y).catch(() => {});
            }
          }
          break;
        } catch {
          await new Promise((r) => setTimeout(r, 400));
        }
      }
      if (mounted && latestSessionIdRef.current === e.payload.id) {
        setReconnecting(false);
      }
    });

    const unlistenReplacedPromise = onSessionReplaced((e) => {
      useAppStore.getState().removeSession(e.payload);
    });

    const unlistenClosePromise = win.onCloseRequested(async (e) => {
      e.preventDefault();
      const activeSessions = await listSessions().catch(() => []);
      const active = activeSessions.find(shownHere);
      if (active) {
        await stopMirror(active.id).catch(() => {});
      }
      await win.destroy().catch(() => win.close().catch(() => {}));
    });
    return () => {
      mounted = false;
      unlistenPromise.then((un) => un()).catch(() => {});
      unlistenRestartingPromise.then((un) => un()).catch(() => {});
      unlistenStartedPromise.then((un) => un()).catch(() => {});
      unlistenReplacedPromise.then((un) => un()).catch(() => {});
      unlistenClosePromise.then((un) => un()).catch(() => {});
    };
  }, [serial, win, activeDisplayMode, shownHere, loadFlexHome]);

  useEffect(() => {
    const unlisten = onFlexHomeState((e) => {
      const currentId = latestSessionIdRef.current ?? sessionRef.current?.id;
      if (e.payload.sessionId !== currentId) return;
      flexHomeSeqRef.current += 1;
      setFlexHome(e.payload.state);
    });
    return () => {
      unlisten.then((un) => un()).catch(() => {});
    };
  }, []);

  useEffect(() => {
    const label = win.label;
    let active = true;

    // Trigger embed reparenting with progressive retry loop for wireless connections
    const attemptEmbed = async () => {
      for (let attempt = 0; attempt < 12 && active; attempt++) {
        try {
          await embedMirror(label, serial);
          break;
        } catch (err) {
          if (!active) break;
          await new Promise((r) => setTimeout(r, 600));
        }
      }
    };
    attemptEmbed();
    let minimized = false;
    const scheduler = createEmbedResizeScheduler(
      (r) => {
        resizeEmbeddedMirror(label, serial, r.w, r.h, r.x, r.y).catch(() => {});
      },
      () => minimized,
      100,
    );
    const updateSize = () => {
      if (!active || !containerRef.current) return;
      const rect = containerRef.current.getBoundingClientRect();
      const scale = window.devicePixelRatio || 1;
      const w = Math.round(rect.width * scale);
      const h = Math.round(rect.height * scale);
      const x = Math.round(rect.left * scale);
      const y = Math.round(rect.top * scale);
      if (w > 0 && h > 0) setIsLandscape(w >= h);
      scheduler.push({ w, h, x, y });
    };

    const ro = new ResizeObserver(() => {
      updateSize();
    });

    if (containerRef.current) {
      ro.observe(containerRef.current);
    }

    const interval = setInterval(() => {
      win
        .isMinimized()
        .then((m) => {
          minimized = m;
          minimizedRef.current = m;
        })
        .catch(() => {});
      updateSize();
    }, 300);

    return () => {
      active = false;
      ro.disconnect();
      clearInterval(interval);
      scheduler.cancel();
    };
  }, [serial, win.label]);

  useEffect(() => {
    const handlePaste = async (e: ClipboardEvent) => {
      const items = e.clipboardData?.items;
      if (!items) return;
      for (const item of Array.from(items)) {
        if (item.type.startsWith("image/")) {
          const file = item.getAsFile();
          if (!file) continue;
          try {
            const buf = await file.arrayBuffer();
            const bytes = Array.from(new Uint8Array(buf));
            const dest = await pushClipboardImage(serial, bytes);
            logActivity({
              kind: "clipboard",
              title: "Pushed clipboard image",
              detail: dest,
            });
            showToast(`Image pushed to ${dest}`, 3000);
          } catch (err) {
            showToast(`Paste failed: ${err}`, 4000);
          }
          break;
        }
      }
    };

    window.addEventListener("paste", handlePaste);
    const unlistenPasteResult = onMirrorClipboardImageResult((e) => {
      if (e.payload.serial !== serial) return;
      if (e.payload.dest) {
        logActivity({
          kind: "clipboard",
          title: "Pushed clipboard image",
          detail: e.payload.dest,
        });
        showToast(`Image pushed to ${e.payload.dest}`, 3000);
      } else if (e.payload.error) {
        showToast(`Paste failed: ${e.payload.error}`, 4000);
      }
    });
    return () => {
      window.removeEventListener("paste", handlePaste);
      unlistenPasteResult.then((un) => un()).catch(() => {});
    };
  }, [serial, showToast]);

  const handleScrollStep = useCallback(
    async (delta: 1 | -1) => {
      if (mode === "camera") return;
      const scroll = useAppStore.getState().modeDefaults[activeDisplayMode].scroll;
      if (scroll.style === "paged") {
        showToast("Scroll speed not used in Paged style", 2000);
        return;
      }
      const live =
        scroll.speed === "auto" ? await getScrollMultiplier(serial).catch(() => null) : null;
      const nextSpeed = stepScrollSpeed(scroll.speed, live, delta);
      editMode(activeDisplayMode, { scroll: { ...scroll, speed: nextSpeed } });
      showToast(
        `Scroll speed ${formatScrollMultiplier(nextSpeed)}x · ${MODE_TAB_LABELS[activeDisplayMode]}`,
        2500,
      );
    },
    [mode, activeDisplayMode, serial, showToast],
  );

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (!e.ctrlKey || !e.altKey || e.metaKey || e.shiftKey) return;
      if (e.key === "=" || e.key === "+" || e.code === "Equal" || e.code === "NumpadAdd") {
        e.preventDefault();
        void handleScrollStep(1);
      } else if (e.key === "-" || e.key === "_" || e.code === "Minus" || e.code === "NumpadSubtract") {
        e.preventDefault();
        void handleScrollStep(-1);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    const unlistenStep = onMirrorScrollStep((e) => {
      if (e.payload.serial === serial) void handleScrollStep(e.payload.delta);
    });
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      unlistenStep.then((un) => un()).catch(() => {});
    };
  }, [serial, handleScrollStep]);

  return (
    <div
      ref={rootRef}
      className="flex h-screen w-screen flex-col overflow-hidden bg-ink-950 text-text select-none"
    >
      {/* Custom Title Bar */}
      <div
        onPointerDown={(e) => {
          if (e.button === 0) {
            win.startDragging().catch(() => {});
          }
        }}
        onDoubleClick={() => {
          win.toggleMaximize().catch(() => {});
        }}
        className="flex h-9 cursor-grab items-center justify-between border-b border-ink-700 bg-ink-900 px-3 shrink-0 select-none active:cursor-grabbing"
      >
        <div className="flex min-w-0 items-center gap-2 pointer-events-none">
          {mode === "camera" ? (
            <>
              <Camera className="h-3.5 w-3.5 text-status-success" />
              <span className="text-xs font-medium text-text-strong">AnyLeap Camera — {serial}</span>
              <span className="rounded bg-status-success-bg border border-status-success/40 px-1.5 py-0.5 text-[9px] font-semibold text-status-success uppercase tracking-wider">
                Studio
              </span>
            </>
          ) : (
            <>
              <GripHorizontal className="h-3.5 w-3.5 text-text-muted" />
              <span className="truncate text-xs font-medium text-text-strong">
                AnyLeap — {serial}
              </span>
              {flexHome === "opening" && (
                <FlexHomeNotice
                  state={flexHome}
                  onChooseApp={() => openPhoneTab(serial, "apps")}
                  onGetCompanion={() => openPhoneTab(serial, "overview")}
                  onUseMirror={useMirrorInstead}
                />
              )}
            </>
          )}
        </div>
        <div
          className="flex items-center gap-0.5"
          onPointerDown={(e) => e.stopPropagation()}
          onClick={(e) => e.stopPropagation()}
        >
          <button
            type="button"
            onClick={() => win.minimize().catch(console.error)}
            className="btn-tactile inline-flex h-7 w-9 items-center justify-center rounded text-text-muted hover:bg-ink-800 hover:text-text-strong"
            aria-label="Minimize"
          >
            <Minus className="h-3 w-3" />
          </button>
          <button
            type="button"
            onClick={() => win.toggleMaximize().catch(console.error)}
            className="btn-tactile inline-flex h-7 w-9 items-center justify-center rounded text-text-muted hover:bg-ink-800 hover:text-text-strong"
            aria-label="Maximize"
          >
            <Square className="h-3 w-3" />
          </button>
          <button
            type="button"
            onClick={async () => {
              const maybeHide = (win as { hide?: () => Promise<void> }).hide;
              if (typeof maybeHide === "function") {
                await maybeHide.call(win).catch(() => {});
              }
              if (sessionRef.current) {
                await stopMirror(sessionRef.current.id).catch(() => {});
              } else {
                const activeSessions = await listSessions().catch(() => []);
                const active = activeSessions.find(shownHere);
                if (active) await stopMirror(active.id).catch(() => {});
              }
              await win.destroy().catch(() => win.close().catch(() => {}));
            }}
            className="btn-tactile inline-flex h-7 w-9 cursor-pointer items-center justify-center rounded text-text-muted hover:bg-status-danger-solid hover:text-text-strong"
            aria-label="Close"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>

      {flexHome && flexHome !== "ready" && flexHome !== "opening" && (
        <FlexHomeNotice
          key={flexHome}
          state={flexHome}
          onChooseApp={() => openPhoneTab(serial, "apps")}
          onGetCompanion={() => openPhoneTab(serial, "overview")}
          onUseMirror={useMirrorInstead}
        />
      )}

      {/* Main Viewport & Integrated Sidebar */}
      <div className="flex flex-1 min-h-0 overflow-hidden flex-wrap">
        {/* Scrcpy Viewport Container */}
        <div
          ref={containerRef}
          id="mirror-viewport"
          className={
            showTaskbar && loadPanelOpen && narrowWindow
              ? "flex-1 basis-[calc(100%-60px)] h-[45%] bg-black relative min-w-0"
              : "flex-1 h-full bg-black relative min-w-0"
          }
        >
          {reconnecting && (
            <div
              role="status"
              className="pointer-events-none absolute inset-0 z-10 flex items-center justify-center"
            >
              <div className="rounded-lg border border-ink-700 bg-ink-900 px-3.5 py-2 text-xs font-medium text-gold-400 shadow-elevated">
                Reconnecting…
              </div>
            </div>
          )}
        </div>

        {showTaskbar && loadPanelOpen && (
          <FlexLoadPanel
            sample={loadSample}
            tasks={tasks}
            labels={appLabels}
            icons={appIcons}
            narrow={narrowWindow}
            onClosePanel={closeLoadPanel}
            onCloseApp={(task) => void handleTaskClose(task)}
            onSize={reportPanelSize}
          />
        )}

        {/* Flush Right Toolbar Sidebar */}
        <div
          className={
            showTaskbar && loadPanelOpen && narrowWindow
              ? "w-[60px] h-[45%] shrink-0 border-l border-ink-700 bg-ink-900 flex flex-col items-stretch overflow-y-auto overflow-x-hidden"
              : "w-[60px] shrink-0 border-l border-ink-700 bg-ink-900 flex flex-col items-stretch overflow-y-auto overflow-x-hidden"
          }
        >
          <ControlBar
            serial={serial}
            sessionId={session?.id}
            config={config}
            orientation="vertical"
            showOrientToggle={mode !== "camera"}
            flexDisplay={flexDisplay}
            isLandscape={isLandscape}
            showScroll={mode !== "camera"}
            sessionMode={mode}
            displayMode={activeDisplayMode}
            onNotice={setNotice}
          />
        </div>
      </div>
      {showTaskbar && taskbarError && (
        <div
          role="alert"
          className="flex shrink-0 items-center justify-between gap-3 border-t border-ink-700 bg-status-warning-bg px-3 py-1.5 text-xs text-status-warning"
        >
          <span className="min-w-0 truncate">{taskbarError}</span>
          <button
            type="button"
            aria-label="Dismiss taskbar message"
            onClick={() => setTaskbarError(null)}
            className="btn-tactile shrink-0 cursor-pointer rounded border border-status-warning/40 px-2 py-0.5 text-[11px] font-medium text-status-warning hover:bg-ink-800"
          >
            Dismiss
          </button>
        </div>
      )}
      {showTaskbar && (
        <FlexTaskbar
          tasks={tasks}
          labels={appLabels}
          icons={appIcons}
          narrow={narrowWindow}
          onHome={(fromMouse) => void handleTaskHome(fromMouse)}
          onAllApps={(fromMouse) => void handleTaskAllApps(fromMouse)}
          onSwitch={(task, fromMouse) => void handleTaskSwitch(task, fromMouse)}
          onClose={(task) => void handleTaskClose(task)}
          rightSlot={
            <FlexLoadMeterButton
              sample={loadSample}
              open={loadPanelOpen}
              narrow={narrowWindow}
              onToggle={() => void toggleLoadPanel()}
            />
          }
        />
      )}
      {notice && (
        <div
          role="status"
          className="popover-panel absolute bottom-4 left-1/2 z-50 flex -translate-x-1/2 items-center gap-3 rounded-lg border border-gold-400/50 bg-ink-800 px-3 py-1.5 text-xs text-gold-400 shadow-elevated"
          style={{ "--transform-origin": "bottom center" } as React.CSSProperties}
        >
          <span>{notice.text}</span>
          {notice.onAction && (
            <button
              type="button"
              onClick={() => {
                notice.onAction?.();
                setNotice(null);
              }}
              className="btn-tactile cursor-pointer rounded border border-gold-400/60 px-2 py-0.5 font-semibold text-gold-400 hover:bg-ink-700"
            >
              {notice.actionLabel}
            </button>
          )}
        </div>
      )}
      {toast && (
        <div
          className="popover-panel absolute bottom-4 left-1/2 -translate-x-1/2 z-50 rounded-lg bg-ink-800 border border-gold-400/50 px-3 py-1.5 text-xs text-gold-400 shadow-elevated"
          style={{ "--transform-origin": "bottom center" } as React.CSSProperties}
        >
          {toast}
        </div>
      )}
    </div>
  );
}
