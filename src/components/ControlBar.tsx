import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  ArrowLeft,
  Bell,
  BellOff,
  Camera,
  Circle,
  Disc,
  FlipHorizontal2,
  HelpCircle,
  Monitor,
  MonitorOff,
  Mouse,
  PhoneOff,
  Power,
  RotateCw,
  Square,
  Video,
  Volume1,
  Volume2,
  X,
  Zap,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { useAppStore } from "@/store/useAppStore";
import { DND_ASKED_LINE, useCompanionDnd } from "@/components/phone/useCompanionDnd";
import { logActivity } from "@/stores/activityStore";
import {
  openNotifications,
  sendKeyevent,
  toggleDeviceOrientation,
  toggleFlexOrientation,
  onScreenPower,
  onSessionStarted,
  onMirrorNotice,
  sendCameraShortcut,
  restartWithScreenOff,
  listSessions,
  stopMirror,
  phoneLinkSetDnd,
  startRecording,
  stopRecording,
  endCall,
  getCallActive,
  getVcamStatus,
  setVcamMirror,
} from "@/lib/tauri";
import { onSide, sessionFor, sessionIdFor } from "@/lib/sessionChoice";
import type { SessionMode } from "@/lib/types";
import type { DisplayMode } from "@/lib/modeSettings";
import { editMode } from "@/lib/modeActions";
import { launchMode } from "@/lib/modeActions";
import { KEYCODE } from "@/lib/keycodes";
import type { ControlConfig } from "@/lib/controlConfig";
import { controlBarGroups, type ControlItem, type ControlSurface, type ControlItemId } from "@/lib/controlBarModel";
import { cn } from "@/lib/utils";
import { Tooltip, type TooltipSide } from "./Tooltip";
import { MorePopover, ICON_BTN, ICON_BTN_DANGER, ICON_BTN_PRESSED } from "./MorePopover";
import { ScrollPopover } from "./ScrollPopover";

const ICON = "h-5 w-5";
const MORE_ICON = "h-4 w-4";

export interface ControlBarNotice {
  text: string;
  actionLabel?: string;
  onAction?: () => void;
}

function iconFor(id: ControlItemId, screenOff: boolean, cls: string): ReactNode {
  switch (id) {
    case "back": return <ArrowLeft className={cls} />;
    case "home": return <Circle className={cls} />;
    case "recents": return <Square className={cls} />;
    case "volUp": return <Volume2 className={cls} />;
    case "volDown": return <Volume1 className={cls} />;
    case "power": return <Power className={cls} />;
    case "screenOff": return screenOff ? <Monitor className={cls} /> : <MonitorOff className={cls} />;
    case "orientToggle": return <RotateCw className={cls} />;
    case "screenshot": return <Camera className={cls} />;
    case "record": return <Disc className={cls} />;
    case "endCall": return <PhoneOff className={cls} />;
    case "notifications": return <Bell className={cls} />;
    case "dnd": return <BellOff className={cls} />;
    case "scroll": return <Mouse className={cls} />;
    case "torch": return <Zap className={cls} />;
    case "zoomIn": return <ZoomIn className={cls} />;
    case "zoomOut": return <ZoomOut className={cls} />;
    case "flipHorizontal": return <FlipHorizontal2 className={cls} />;
    case "cameraHelp": return <HelpCircle className={cls} />;
    case "stopCamera": return <Power className={cls} />;
    default: return null;
  }
}

/** Android nav + media/power keys for a device (via adb input), grouped
 *  Navigate / Sound / Screen / Capture with a More popover (SPEC-28 phase 3).
 *  Which buttons show is driven by the user's control-bar config. */
export function ControlBar({
  serial,
  config,
  orientation,
  showOrientToggle = false,
  flexDisplay = false,
  isLandscape = true,
  showScroll = true,
  sessionMode = "display",
  displayMode,
  surface = "embedded",
  onNotice,
  onOpenSettings,
  sessionId,
}: {
  serial: string;
  config: ControlConfig;
  orientation: "horizontal" | "vertical";
  /** Show orientation button (physical rotate in Mirror, portrait/landscape swap in Flex). */
  showOrientToggle?: boolean;
  /** True when running in Flex virtual display mode. */
  flexDisplay?: boolean;
  /** Current viewport orientation in Flex (used for Switch to portrait/landscape label). */
  isLandscape?: boolean;
  /** Scroll quick-settings popover; hidden in Camera automatically. */
  showScroll?: boolean;
  sessionMode?: SessionMode;
  /** Active display mode preset ("mirror" | "flex" | "hifi") whose scroll settings are edited. */
  displayMode?: DisplayMode;
  /** `collapsed` only applies on the floating control window. */
  surface?: ControlSurface;
  /** Receives transient notices (e.g. recording saved). Falls back to a local toast. */
  onNotice?: (notice: ControlBarNotice) => void;
  /** Optional override for the Scroll popover "All settings" link. */
  onOpenSettings?: (mode: DisplayMode) => void;
  /** Exact session shown in this window so keys never hit another session on the phone. */
  sessionId?: string;
}) {
  const setError = useAppStore((s) => s.setError);
  const sessions = useAppStore((s) => s.sessions);
  const sessionModes = useAppStore((s) => s.sessionModes);
  const currentMode = useAppStore((s) => s.currentMode);
  const upsertSession = useAppStore((s) => s.upsertSession);
  const deviceToggles = useAppStore((s) => s.deviceToggles);
  const setDeviceToggle = useAppStore((s) => s.setDeviceToggle);
  const toggles = deviceToggles[serial];
  const screenOff = !!toggles?.screenOff;
  const [torchOn, setTorchOn] = useState(false);
  const [showGuide, setShowGuide] = useState(false);
  // Do Not Disturb is the Companion's: without one that may switch it, there is no button.
  const dnd = useCompanionDnd(serial);
  const dndOn = dnd?.connected && dnd.canSet ? dnd.on : null;
  const [recBusy, setRecBusy] = useState(false);
  const [inCall, setInCall] = useState(false);
  const [localNotice, setLocalNotice] = useState<ControlBarNotice | null>(null);
  const onNoticeRef = useRef(onNotice);
  onNoticeRef.current = onNotice;

  const side = surface === "floating" ? "floating" : "embedded";
  const chosen =
    (sessionId ? sessions.find((s) => s.id === sessionId) : undefined) ??
    sessionFor(sessions, serial, side);
  const recordingSession = chosen?.recording_path ? chosen : undefined;
  const activeSession = chosen?.mode !== "camera" ? chosen : undefined;
  const isRecording = !!recordingSession;
  const recordingPath = recordingSession?.recording_path ?? null;
  const camera = sessionMode === "camera";
  const resolvedSessionMode = activeSession ? sessionModes[activeSession.id] : undefined;
  const activeDisplayMode: DisplayMode =
    displayMode ??
    (resolvedSessionMode && resolvedSessionMode !== "camera"
      ? resolvedSessionMode
      : launchMode(currentMode));

  useEffect(() => {
    let cancelled = false;
    if (!camera && typeof listSessions === "function") {
      listSessions()
        .then((list) => {
          if (cancelled || !Array.isArray(list)) return;
          const active = sessionFor(list, serial, side);
          if (active && active.mode !== "camera" && typeof active.turn_screen_off === "boolean") {
            setDeviceToggle(serial, "screenOff", active.turn_screen_off);
          }
        })
        .catch(() => {});
    }
    let unlistenPower: Promise<() => void> = Promise.resolve(() => {});
    let unlistenStarted: Promise<() => void> = Promise.resolve(() => {});
    let unlistenMirrorNotice: Promise<() => void> = Promise.resolve(() => {});
    try {
      if (typeof onScreenPower === "function") {
        unlistenPower = onScreenPower((e) => {
          if (e.payload.serial === serial) {
            setDeviceToggle(serial, "screenOff", e.payload.off);
          }
        }).catch(() => () => {});
      }
      if (typeof onSessionStarted === "function") {
        unlistenStarted = onSessionStarted((e) => {
          if (
            e.payload.serial === serial &&
            e.payload.mode !== "camera" &&
            onSide(e.payload, side) &&
            typeof e.payload.turn_screen_off === "boolean"
          ) {
            setDeviceToggle(serial, "screenOff", e.payload.turn_screen_off);
          }
        }).catch(() => () => {});
      }
      if (typeof onMirrorNotice === "function") {
        unlistenMirrorNotice = onMirrorNotice((e) => {
          if (e.payload.serial === serial) {
            const n = { text: e.payload.text };
            if (onNoticeRef.current) onNoticeRef.current(n);
            else setLocalNotice(n);
          }
        }).catch(() => () => {});
      }
    } catch {
      // Ignore outside Tauri runtime.
    }
    return () => {
      cancelled = true;
      void unlistenPower.then((fn) => fn()).catch(() => {});
      void unlistenStarted.then((fn) => fn()).catch(() => {});
      void unlistenMirrorNotice.then((fn) => fn()).catch(() => {});
    };
  }, [serial, camera, side, setDeviceToggle]);

  // End call is only offered during a call: poll the call state while enabled.
  useEffect(() => {
    if (camera || !config.buttons.endCall) {
      setInCall(false);
      return;
    }
    let cancelled = false;
    const poll = () => {
      if (document.hidden) return;
      getCallActive(serial)
        .then((active) => {
          if (!cancelled) setInCall(active);
        })
        .catch(() => {
          if (!cancelled) setInCall(false);
        });
    };
    poll();
    const id = setInterval(poll, 4000);
    return () => {
      cancelled = true;
      clearInterval(id);
    };
  }, [serial, camera, config.buttons.endCall]);

  useEffect(() => {
    if (!localNotice) return;
    const id = setTimeout(() => setLocalNotice(null), 8000);
    return () => clearTimeout(id);
  }, [localNotice]);

  const notify = (n: ControlBarNotice) => (onNotice ? onNotice(n) : setLocalNotice(n));
  const err = (e: unknown) => setError(String(e));
  // Which session the backend is to take: prefer the explicit window session id.
  const named = async (): Promise<[] | [string]> => {
    if (sessionId) return [sessionId];
    const list = await listSessions().catch(() => sessions);
    const id = sessionIdFor(list ?? sessions, serial, side);
    return id ? [id] : [];
  };
  const key = (code: number) => {
    if (sessionId) {
      return sendKeyevent(serial, code, sessionId).catch(err);
    }
    return named()
      .then((id) => sendKeyevent(serial, code, ...id))
      .catch(err);
  };

  const toggleRecord = () => {
    if (recBusy) return;
    setRecBusy(true);
    const wasRecording = isRecording;
    const savedPath = recordingPath;
    named()
      .then((id) =>
        wasRecording ? stopRecording(serial, ...id) : startRecording(serial, ...id),
      )
      .then((next) => {
      upsertSession(next);
      if (wasRecording) {
        notify({
          text: "Recording saved",
          actionLabel: savedPath ? "Show in folder" : undefined,
          onAction: savedPath ? () => revealItemInDir(savedPath).catch(err) : undefined,
        });
      }
    })
      .catch(err)
      .finally(() => setRecBusy(false));
  };

  const toggleDnd = () => {
    if (dndOn === null) return;
    phoneLinkSetDnd(serial, !dndOn)
      .then((outcome) => {
        if (outcome === "asked_on_phone") notify({ text: DND_ASKED_LINE });
      })
      .catch(err);
  };

  const toggleScreenOff = () => {
    const next = !screenOff;
    if (camera) {
      void named()
        .then((id) => sendKeyevent(serial, KEYCODE.POWER, ...id))
        .then(() => setDeviceToggle(serial, "screenOff", next))
        .catch(err);
    } else {
      named()
        .then((id) => restartWithScreenOff(serial, next, ...id))
        .then((session) => {
          if (session) {
            upsertSession(session);
          }
          setDeviceToggle(serial, "screenOff", session?.turn_screen_off ?? next);
        })
        .catch(err);
    }
  };
  const rotate = () => {
    if (camera) {
      void named().then((id) => sendCameraShortcut(serial, "rotate_cw", ...id)).catch(err);
    } else if (flexDisplay) {
      void named().then((id) => toggleFlexOrientation(serial, ...id)).catch(err);
    } else {
      toggleDeviceOrientation(serial).catch(err);
    }
  };
  const mirrorHorizontal = useAppStore((s) => s.modeDefaults.camera.mirrorHorizontal);
  const [vcamInUse, setVcamInUse] = useState(false);

  useEffect(() => {
    if (!camera || typeof getVcamStatus !== "function") {
      setVcamInUse(false);
      return;
    }
    let active = true;
    const poll = () => {
      getVcamStatus()
        .then((s) => {
          if (active) setVcamInUse(!!s.inUse);
        })
        .catch(() => {});
    };
    poll();
    const id = window.setInterval(poll, 3000);
    return () => {
      active = false;
      window.clearInterval(id);
    };
  }, [camera]);

  const toggleFlipHorizontal = () => {
    const next = !mirrorHorizontal;
    editMode("camera", { mirrorHorizontal: next });
    if (typeof setVcamMirror === "function") {
      setVcamMirror(next).catch(err);
    }
  };

  const toggleTorch = () => {
    const next = !torchOn;
    void named()
      .then((id) => sendCameraShortcut(serial, next ? "torch_on" : "torch_off", ...id))
      .then(() => setTorchOn(next))
      .catch(err);
  };
  const stopCameraStream = async () => {
    if (sessionId) {
      stopMirror(sessionId).catch(err);
      return;
    }
    const list = await listSessions().catch(() => []);
    const current = list.find((s) => s.serial === serial && s.mode === "camera");
    if (current) stopMirror(current.id).catch(err);
  };

  const activate = (item: ControlItem) => {
    switch (item.id) {
      case "back": void key(KEYCODE.BACK); break;
      case "home": void key(KEYCODE.HOME); break;
      case "recents": void key(KEYCODE.RECENTS); break;
      case "volUp": void key(KEYCODE.VOLUME_UP); break;
      case "volDown": void key(KEYCODE.VOLUME_DOWN); break;
      case "power": void key(KEYCODE.POWER); break;
      case "screenOff": toggleScreenOff(); break;
      case "orientToggle": rotate(); break;
      case "screenshot":
        void key(KEYCODE.SCREENSHOT);
        logActivity({ kind: "screenshot", title: "Screenshot taken", detail: serial });
        break;
      case "record": toggleRecord(); break;
      case "endCall": void named().then((id) => endCall(serial, ...id)).catch(err); break;
      case "notifications": openNotifications(serial).catch(err); break;
      case "dnd": toggleDnd(); break;
      case "torch": toggleTorch(); break;
      case "zoomIn": void named().then((id) => sendCameraShortcut(serial, "zoom_in", ...id)).catch(err); break;
      case "zoomOut": void named().then((id) => sendCameraShortcut(serial, "zoom_out", ...id)).catch(err); break;
      case "flipHorizontal": toggleFlipHorizontal(); break;
      case "cameraHelp": setShowGuide((v) => !v); break;
      case "stopCamera": void stopCameraStream(); break;
    }
  };

  const model = useMemo(
    () =>
      controlBarGroups(config, sessionMode, {
        inCall,
        isRecording,
        screenOff,
        torchOn,
        mirrorHorizontal,
        dnd: dndOn,
        showOrient: showOrientToggle,
        flexDisplay,
        isLandscape,
        showScroll,
      }, surface),
    [config, sessionMode, surface, inCall, isRecording, screenOff, torchOn, mirrorHorizontal, dndOn, showOrientToggle, flexDisplay, isLandscape, showScroll],
  );

  const vertical = orientation === "vertical";
  const tipSide: TooltipSide = vertical ? "left" : "bottom";
  const popoverSide: TooltipSide = vertical ? "left" : "right";

  const moreIcons: Partial<Record<string, ReactNode>> = {};
  for (const item of model.more) moreIcons[item.id] = iconFor(item.id, screenOff, MORE_ICON);

  const renderItem = (item: ControlItem) => {
    if (item.id === "scroll") {
      return (
        <ScrollPopover
          key={item.id}
          serial={serial}
          mode={activeDisplayMode}
          side={popoverSide}
          onOpenSettings={onOpenSettings}
        />
      );
    }
    const toggle = item.kind === "toggle";
    return (
      <Tooltip key={item.id} label={item.label} hint={item.hint} side={tipSide}>
        <button
          type="button"
          aria-label={item.label}
          aria-pressed={toggle ? !!item.pressed : undefined}
          disabled={item.id === "record" && recBusy}
          className={cn(
            ICON_BTN,
            item.danger && ICON_BTN_DANGER,
            item.pressed && !item.danger && ICON_BTN_PRESSED,
          )}
          onClick={() => activate(item)}
        >
          <span className="relative inline-flex items-center justify-center">
            {iconFor(item.id, screenOff, ICON)}
            {item.id === "record" && item.pressed && (
              <span className="absolute -right-1 -top-1 h-2 w-2 rounded-full bg-status-danger" />
            )}
          </span>
        </button>
      </Tooltip>
    );
  };

  const container = vertical ? "flex h-full min-h-min flex-col items-center p-2.5" : "border-t border-ink-700 px-3 py-3";
  const wrap = vertical ? "flex w-full flex-1 flex-col items-center gap-1.5" : "flex flex-wrap items-center gap-2";
  const divider = vertical ? (
    <div role="separator" className="my-0.5 h-px w-8 bg-ink-700" />
  ) : (
    <div role="separator" aria-orientation="vertical" className="mx-1 h-6 w-px bg-ink-700" />
  );

  return (
    <div className={container} role="toolbar" aria-label="Phone controls" aria-orientation={orientation}>
      <div className={wrap}>
        {model.groups.map((g, i) => (
          <div
            key={g.id}
            role="group"
            aria-label={g.label}
            className={vertical ? "flex flex-col items-center gap-1.5" : "flex items-center gap-2"}
          >
            {i > 0 && divider}
            {g.items.map(renderItem)}
          </div>
        ))}
        {model.more.length > 0 && (
          <div className={vertical ? "mt-auto flex flex-col items-center gap-1.5 pt-1.5" : "flex items-center gap-2"}>
            {!vertical && divider}
            <MorePopover
              items={model.more}
              icons={moreIcons}
              onActivate={activate}
              side={vertical ? "left" : "right"}
            />
          </div>
        )}
        {camera && vcamInUse && (
          <div
            role="status"
            aria-live="polite"
            className="inline-flex items-center gap-1 rounded-full border border-status-success/40 bg-ink-950 px-2 py-0.5 text-[10px] font-medium text-status-success"
          >
            <Video className="h-3 w-3" aria-hidden="true" />
            <span>In use</span>
          </div>
        )}
      </div>
      {localNotice && (
        <div
          role="status"
          className="popover-panel fixed bottom-4 left-1/2 z-50 flex -translate-x-1/2 items-center gap-3 rounded-lg border border-gold-400/50 bg-ink-800 px-3 py-1.5 text-xs text-gold-400 shadow-elevated"
        >
          <span>{localNotice.text}</span>
          {localNotice.onAction && (
            <button
              type="button"
              onClick={localNotice.onAction}
              className="btn-tactile cursor-pointer rounded border border-gold-400/60 px-2 py-0.5 font-semibold text-gold-400 hover:bg-ink-700"
            >
              {localNotice.actionLabel}
            </button>
          )}
        </div>
      )}
      {showGuide && (
        <div className="modal-backdrop fixed inset-0 z-50 flex items-center justify-center bg-ink-950/80 p-4">
          <div className="modal-panel relative w-full max-w-sm space-y-3 rounded-xl border border-ink-700 bg-ink-900 p-4 text-left shadow-elevated">
            <div className="flex items-center justify-between border-b border-ink-700 pb-2">
              <div className="flex items-center gap-2 text-xs font-bold text-mist-300">
                <Video className="h-4 w-4" />
                <span>Use AnyLeap Camera in any app</span>
              </div>
              <button
                type="button"
                aria-label="Close"
                onClick={() => setShowGuide(false)}
                className="btn-tactile rounded p-1 text-text-muted hover:bg-ink-800 hover:text-text-strong"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>
            <ol className="list-inside list-decimal space-y-2 text-[11px] leading-relaxed text-text">
              <li>
                In your video-call or streaming app, add a <strong className="text-text-strong">window capture</strong>{" "}
                source (or share this window).
              </li>
              <li>
                Select <strong className="text-gold-400">AnyLeap Camera Studio</strong>.
              </li>
              <li>
                If the app offers a virtual camera, start it and choose it as your camera in the call settings.
              </li>
            </ol>
            <button
              type="button"
              onClick={() => setShowGuide(false)}
              className="btn-tactile w-full cursor-pointer rounded-lg bg-gold-400 py-1.5 text-xs font-semibold text-ink-950 hover:bg-gold-600"
            >
              Got it
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
