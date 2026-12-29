/** What a Flex window does for its taskbar and Phone load panel (SPEC-47), whichever way its
 * session is reached: over `adb` (`EmbeddedMirrorWindow`) or through the phone helper
 * (`FlexLinkWindow`). The `flex_*` commands choose the way by the session id. */
import { useCallback, useEffect, useRef, useState, type RefObject } from "react";
import {
  flexAllApps,
  flexCloseTask,
  flexGoHome,
  flexListTasks,
  flexLoadSample,
  flexSwitchTask,
  setFlexLoadPanelOpen,
} from "@/lib/tauri";
import { phoneListApps } from "@/services/phoneHubService";
import { appIcons as iconLoader } from "./phone/useAppIcon";
import { FLEX_COMPACT_WIDTH } from "./FlexTaskbar";
import { FLEX_LOAD_PANEL_WIDTH } from "./FlexLoadPanel";
import { createLoadPoller } from "@/lib/flexLoad";
import { openPhoneTab } from "@/lib/modeActions";
import type { FlexLoadSample, FlexTask } from "@/lib/types";

/** How long a missing app icon waits before it is asked for again. */
const ICON_RETRY_MS = 30_000;

export function useFlexTaskbar({
  sessionId,
  currentId,
  serial,
  isFlex,
  shown,
  label,
  rootRef,
  minimizedRef,
  focusPicture,
}: {
  /** The session the taskbar is for; none while there is none. */
  sessionId: string | undefined;
  /** The window's session now: an answer for another one is dropped. */
  currentId: () => string | undefined;
  serial: string;
  isFlex: boolean;
  /** The taskbar is shown: the setting is on, in a Flex window. */
  shown: boolean;
  /** The window's label, which grows for the load panel. */
  label: string;
  rootRef: RefObject<HTMLDivElement | null>;
  minimizedRef: RefObject<boolean>;
  focusPicture: (fromMouse: boolean) => void;
}) {
  const [error, setError] = useState<string | null>(null);
  const [tasks, setTasks] = useState<FlexTask[]>([]);
  const [labels, setLabels] = useState<Record<string, string>>({});
  const [icons, setIcons] = useState<Record<string, string | null>>({});
  const iconAskedAtRef = useRef(new Map<string, number>());
  const tasksInFlightRef = useRef<symbol | null>(null);
  const tasksEpochRef = useRef(0);
  const wakeLoadPollRef = useRef<(() => void) | null>(null);
  const [narrow, setNarrow] = useState(false);
  const [panelOpen, setPanelOpen] = useState(false);
  const panelOpenRef = useRef(false);
  panelOpenRef.current = panelOpen;
  const [sample, setSample] = useState<FlexLoadSample | null>(null);
  const currentIdRef = useRef(currentId);
  currentIdRef.current = currentId;

  const refreshTasks = useCallback(async (sid: string, force = false) => {
    if (!force && tasksInFlightRef.current) return;
    const epoch = force ? ++tasksEpochRef.current : tasksEpochRef.current;
    const read = Symbol();
    tasksInFlightRef.current = read;
    try {
      const next = await flexListTasks(sid);
      if (epoch === tasksEpochRef.current && sid === currentIdRef.current() && Array.isArray(next)) {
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
    if (!el || typeof ResizeObserver !== "function") return;
    const check = () => setNarrow(el.getBoundingClientRect().width <= FLEX_COMPACT_WIDTH);
    check();
    const ro = new ResizeObserver(check);
    ro.observe(el);
    return () => ro.disconnect();
  }, [rootRef]);

  // Load app labels once per serial for the Flex taskbar.
  useEffect(() => {
    if (!isFlex) return;
    let active = true;
    if (typeof phoneListApps !== "function") return;
    Promise.resolve(phoneListApps(serial))
      .then((apps) => {
        if (!active || !Array.isArray(apps)) return;
        const map: Record<string, string> = {};
        for (const a of apps) map[a.package] = a.label;
        setLabels(map);
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [isFlex, serial]);

  // Lazily fetch icons for packages shown on the Flex taskbar. Every read of the
  // list comes through here, which is what asks again for a missing one.
  useEffect(() => {
    if (!isFlex) return;
    for (const { package: pkg } of tasks) {
      const asked = iconAskedAtRef.current.get(pkg);
      if (asked !== undefined && Date.now() - asked < ICON_RETRY_MS) continue;
      iconAskedAtRef.current.set(pkg, Date.now());
      void iconLoader.load(serial, pkg).then((url) => {
        if (!url) return;
        setIcons((prev) => (prev[pkg] === url ? prev : { ...prev, [pkg]: url }));
      });
    }
  }, [isFlex, serial, tasks]);

  const setRoom = useCallback(
    async (open: boolean) => {
      if (typeof setFlexLoadPanelOpen !== "function") return;
      await setFlexLoadPanelOpen(label, open, FLEX_LOAD_PANEL_WIDTH).catch(() => false);
    },
    [label],
  );

  // If the user turns Show taskbar off while the panel is open, close it and give width back.
  useEffect(() => {
    if (!shown && panelOpenRef.current) {
      setPanelOpen(false);
      void setRoom(false);
    }
  }, [shown, setRoom]);

  const togglePanel = useCallback(async () => {
    const next = !panelOpenRef.current;
    if (next) {
      // Grow the window first so the picture keeps its size when the screen has room.
      await setRoom(true);
      setPanelOpen(true);
    } else {
      setPanelOpen(false);
      await setRoom(false);
    }
    wakeLoadPollRef.current?.();
  }, [setRoom]);

  const closePanel = useCallback(() => {
    if (!panelOpenRef.current) return;
    setPanelOpen(false);
    void setRoom(false);
    wakeLoadPollRef.current?.();
  }, [setRoom]);

  // One poller per session: opening or closing the panel keeps the last sample
  // and only changes the pacing timer so readings never overlap.
  useEffect(() => {
    setSample(null);
    if (!shown || !sessionId || typeof flexLoadSample !== "function") {
      wakeLoadPollRef.current = null;
      return;
    }
    const sid = sessionId;
    let active = true;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const poller = createLoadPoller({
      getSnapshot: () => ({
        panelOpen: panelOpenRef.current,
        hidden: document.hidden,
        minimized: minimizedRef.current ?? false,
      }),
      readLoad: (includeMemory) => flexLoadSample(sid, includeMemory),
      onSample: (next) => {
        if (active && sid === currentIdRef.current()) setSample(next);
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
  }, [shown, sessionId, minimizedRef]);

  // Reset and poll the open apps list for the active Flex session.
  useEffect(() => {
    setTasks([]);
    setError(null);
    if (!shown || !sessionId || typeof flexListTasks !== "function") return;
    const sid = sessionId;
    let active = true;
    const poll = () => {
      if (!active || minimizedRef.current || document.hidden) return;
      void refreshTasks(sid);
    };
    poll();
    const timer = setInterval(poll, 1500);
    return () => {
      active = false;
      clearInterval(timer);
    };
  }, [shown, sessionId, refreshTasks, minimizedRef]);

  // A command that fails after its session is gone has nothing to say here.
  const report = useCallback((sid: string, err: unknown) => {
    if (sid === currentIdRef.current()) setError(String(err));
  }, []);

  const home = useCallback(
    async (fromMouse: boolean) => {
      const sid = currentIdRef.current();
      if (!sid) return;
      setError(null);
      tasksEpochRef.current += 1;
      try {
        await flexGoHome(sid);
        focusPicture(fromMouse);
        await refreshTasks(sid, true);
      } catch (err) {
        report(sid, err);
      }
    },
    [refreshTasks, focusPicture, report],
  );

  const allApps = useCallback(
    async (fromMouse: boolean) => {
      const sid = currentIdRef.current();
      if (!sid) return;
      setError(null);
      tasksEpochRef.current += 1;
      try {
        const outcome = await flexAllApps(sid);
        if (outcome === "openPhoneApps") {
          openPhoneTab(serial, "apps");
        } else {
          focusPicture(fromMouse);
        }
        await refreshTasks(sid, true);
      } catch (err) {
        report(sid, err);
      }
    },
    [serial, refreshTasks, focusPicture, report],
  );

  const switchTo = useCallback(
    async (task: number, fromMouse: boolean) => {
      const sid = currentIdRef.current();
      if (!sid) return;
      setError(null);
      tasksEpochRef.current += 1;
      try {
        await flexSwitchTask(sid, task);
        focusPicture(fromMouse);
        await refreshTasks(sid, true);
      } catch (err) {
        report(sid, err);
        await refreshTasks(sid, true);
      }
    },
    [refreshTasks, focusPicture, report],
  );

  const close = useCallback(
    async (task: number) => {
      const sid = currentIdRef.current();
      if (!sid) return;
      setError(null);
      const epoch = ++tasksEpochRef.current;
      try {
        // Never remove optimistically: only replace after the phone confirms it is gone.
        const updated = await flexCloseTask(sid, task);
        if (epoch === tasksEpochRef.current && sid === currentIdRef.current() && Array.isArray(updated)) {
          setTasks(updated);
        }
      } catch (err) {
        report(sid, err);
        await refreshTasks(sid, true);
      }
    },
    [refreshTasks, report],
  );

  const dismissError = useCallback(() => setError(null), []);

  return {
    tasks,
    labels,
    icons,
    narrow,
    sample,
    panelOpen,
    togglePanel,
    closePanel,
    error,
    dismissError,
    home,
    allApps,
    switchTo,
    close,
  };
}
