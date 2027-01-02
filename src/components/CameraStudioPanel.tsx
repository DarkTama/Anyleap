import { useCallback, useEffect, useRef, useState } from "react";
import {
  Camera,
  CheckCircle2,
  FlipHorizontal2,
  Loader2,
  Mic,
  MicOff,
  Pause,
  Play,
  RefreshCw,
  RotateCcw,
  RotateCw,
  Square,
  Video,
  Zap,
} from "lucide-react";
import { selectClass, optionClass } from "@/lib/styles";
import {
  captureVcamPhoto,
  vcamPreviewDrawn,
  vcamPreviewUnwatch,
  vcamPreviewWatch,
  getVcamStatus,
  listDeviceCameras,
  registerVcam,
  sendCameraShortcut,
  setVcamFraming,
  setVcamPaused,
  startCameraMirror,
  startVcamTest,
  stopMirror,
  stopVcam,
  updateVcamSettings,
} from "@/lib/tauri";
import { drawPreview } from "@/lib/previewFrame";
import { adbActionMessage, isLinkOnly } from "@/lib/deviceStatus";
import type { CameraDeviceOption, VcamStatus } from "@/lib/types";
import { editMode } from "@/lib/modeActions";
import { toCameraSettings, type CameraBitrate } from "@/lib/modeSettings";
import { useAppStore } from "@/store/useAppStore";
import { logActivity } from "@/stores/activityStore";

interface CameraStudioPanelProps {
  serial: string | null;
  deviceName: string | null;
  autoStartSignal?: number;
  /** The signal was acted on: the parent drops it, so that a panel mounted anew does not. */
  onAutoStartHandled?: () => void;
  /** Written with its activity entries, so the phone's page shows them. */
  deviceId?: string;
}

const RESOLUTIONS = [
  { value: "1280x720", label: "720p HD (1280×720) — Recommended" },
  { value: "1920x1080", label: "1080p FHD (1920×1080)" },
  { value: "640x480", label: "480p SD (640×480)" },
];

const CURATED_WEBCAM_SIZES = new Set([
  "1920x1080",
  "1280x960",
  "1280x720",
  "960x720",
  "800x600",
  "720x480",
  "640x480",
]);

const cameraListCache = new Map<string, CameraDeviceOption[]>();

export function clearCameraListCache() {
  cameraListCache.clear();
}

function parseSizePixels(s: string): [number, number] | null {
  const [wStr, hStr] = s.split("x");
  const w = Number(wStr);
  const h = Number(hStr);
  if (!Number.isFinite(w) || !Number.isFinite(h) || w <= 0 || h <= 0) return null;
  return [w, h];
}

function formatResolutionLabel(size: string): string {
  if (size === "1280x720") return "720p HD (1280×720) — Recommended";
  if (size === "1920x1080") return "1080p FHD (1920×1080)";
  if (size === "640x480") return "480p SD (640×480)";
  const dims = parseSizePixels(size);
  if (!dims) return size;
  return `${dims[0]}×${dims[1]}`;
}

function lensLabel(cam: CameraDeviceOption): string {
  if (!cam.zoom) return `Camera ${cam.id} (${cam.facing.toUpperCase()}) — ${cam.resolution}`;
  const side = cam.facing === "front" ? "Front" : cam.facing === "external" ? "External" : "Rear";
  return `${side} ${Math.round(cam.zoom * 100) / 100}x — ${cam.resolution}`;
}

export function CameraStudioPanel({
  serial,
  deviceName,
  autoStartSignal = 0,
  onAutoStartHandled,
  deviceId,
}: CameraStudioPanelProps) {
  const camera = useAppStore((s) => s.modeDefaults.camera);
  const sessions = useAppStore((s) => s.sessions);
  const upsertSession = useAppStore((s) => s.upsertSession);
  const removeSession = useAppStore((s) => s.removeSession);

  const [cameras, setCameras] = useState<CameraDeviceOption[]>([]);
  const [loadingLenses, setLoadingLenses] = useState(false);
  const [vcamStatus, setVcamStatus] = useState<VcamStatus | null>(null);
  const [hasPicture, setHasPicture] = useState(false);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const [busy, setBusy] = useState(false);
  const [capturing, setCapturing] = useState(false);
  const [savedPhotoPath, setSavedPhotoPath] = useState<string | null>(null);
  const [settingUp, setSettingUp] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const dragRef = useRef<{
    x: number;
    y: number;
    panX: number;
    panY: number;
    w: number;
    h: number;
  } | null>(null);

  // There is one virtual camera, so a session of it is this panel's to stop also after the
  // phone's serial changed (adb came back, or the link took over).
  const activeCameraSession = serial
    ? (sessions.find((s) => s.serial === serial && s.mode === "camera") ??
      sessions.find((s) => s.mode === "camera" && s.id.startsWith("vcam-")))
    : undefined;
  const isStreaming = Boolean(activeCameraSession || (vcamStatus?.active && vcamStatus.state !== "test"));
  const isTesting = Boolean(vcamStatus?.active && vcamStatus.state === "test");
  // Only the Companion reaches this phone: no adb, so no microphone either.
  const overLink = useAppStore((s) => isLinkOnly(serial, s.devices));
  const waiting = vcamStatus?.state === "waiting_for_phone";
  // Asking again for a camera that the phone itself is using.
  const cameraTaken = vcamStatus?.state === "phone_camera_busy";
  // What a session without a running picture is doing. A scrcpy preview window (no virtual
  // camera) has no such state: it runs as long as its session does.
  const trouble = waiting
    ? { badge: "WAITING", dot: "bg-status-warning" }
    : cameraTaken
      ? { badge: "PHONE BUSY", dot: "bg-status-warning" }
      : vcamStatus?.state === "reconnecting"
        ? { badge: "RECONNECTING", dot: "bg-status-warning" }
        : vcamStatus?.state === "connecting"
          ? { badge: "CONNECTING", dot: "bg-status-warning" }
          : vcamStatus?.state === "error"
            ? { badge: "ERROR", dot: "bg-status-danger" }
            : null;
  const running = isStreaming && !trouble;
  // The phone's camera refused 60 frames a second and opened slower.
  const loweredFps = running ? (vcamStatus?.loweredFps ?? null) : null;

  const refreshStatus = useCallback(() => {
    if (typeof getVcamStatus !== "function") return;
    getVcamStatus()
      .then((s) => setVcamStatus(s))
      .catch(() => {});
  }, []);

  // The Companion names lenses and rates that adb does not.
  const listKey = `${overLink ? "link" : "adb"}:${serial}`;
  const fetchLenses = useCallback(
    (force = false) => {
      if (!serial || typeof listDeviceCameras !== "function") {
        setCameras([]);
        return;
      }
      if (!force) {
        const cached = cameraListCache.get(listKey);
        if (cached) {
          setCameras(cached);
          return;
        }
      }
      setLoadingLenses(true);
      listDeviceCameras(serial)
        .then((cams) => {
          const list = cams ?? [];
          if (list.length > 0) {
            cameraListCache.set(listKey, list);
          }
          setCameras(list);
        })
        .catch(() => setCameras([]))
        .finally(() => setLoadingLenses(false));
    },
    [serial, listKey],
  );

  useEffect(() => {
    fetchLenses();
  }, [fetchLenses]);

  useEffect(() => {
    refreshStatus();
    const id = window.setInterval(refreshStatus, 2000);
    return () => window.clearInterval(id);
  }, [refreshStatus]);

  const active = Boolean(vcamStatus?.active);
  const previewing = active && vcamStatus?.state !== "test";

  useEffect(() => {
    if (!active) setHasPicture(false);
  }, [active]);

  useEffect(() => {
    if (!previewing || typeof vcamPreviewWatch !== "function") return;
    let alive = true;
    let drawn = 0;
    const watching = vcamPreviewWatch((message) => {
      if (!alive) return;
      const canvas = canvasRef.current;
      if (canvas) {
        try {
          drawPreview(canvas, message);
          setHasPicture(true);
        } catch (e) {
          console.warn("[camera] preview", e);
        }
      }
      // Also for one that could not be drawn, or no other would come.
      void vcamPreviewDrawn(++drawn).catch(() => {});
    });
    watching.catch(() => {});
    return () => {
      alive = false;
      void watching.then(vcamPreviewUnwatch).catch(() => {});
    };
  }, [previewing]);

  const pushLiveFraming = useCallback(
    (patch: Partial<typeof camera>) => {
      const next = { ...camera, ...patch };
      editMode("camera", patch);
      if (isStreaming && typeof setVcamFraming === "function") {
        void setVcamFraming({
          rotationDeg: next.rotationDeg,
          mirrorHorizontal: next.mirrorHorizontal,
          fitMode: next.fitMode,
          zoom: next.zoom,
          panX: next.panX,
          panY: next.panY,
        }).catch(() => {});
      }
    },
    [camera, isStreaming],
  );

  const handleStart = useCallback(async () => {
    if (!serial || busy) return;
    setBusy(true);
    setError(null);
    try {
      const settings = toCameraSettings(camera);
      const session = await startCameraMirror(serial, settings);
      upsertSession(session);
      // A refusal can end the session before its id is known here.
      if (session.id.startsWith("vcam-")) {
        const status = await getVcamStatus();
        setVcamStatus(status);
        if (!status.active && status.lastError) removeSession(session.id);
      }
      refreshStatus();
      logActivity({
        kind: "camera",
        title: `Started Camera Studio on ${deviceName ?? serial}`,
        deviceId,
      });
    } catch (e) {
      setError(adbActionMessage(e, serial));
    } finally {
      setBusy(false);
    }
  }, [serial, busy, camera, upsertSession, removeSession, refreshStatus, deviceName, deviceId]);

  const handleStop = useCallback(async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      if (activeCameraSession) {
        await stopMirror(activeCameraSession.id);
        removeSession(activeCameraSession.id);
      } else if (typeof stopVcam === "function") {
        await stopVcam();
      }
      setHasPicture(false);
      refreshStatus();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }, [busy, activeCameraSession, removeSession, refreshStatus]);

  // One start for each signal: a session that ends by itself (declined, stopped on the
  // phone) must not ask the phone again.
  const handledSignal = useRef(0);
  useEffect(() => {
    if (autoStartSignal === 0) handledSignal.current = 0;
    if (autoStartSignal === 0 || autoStartSignal === handledSignal.current || !serial) return;
    handledSignal.current = autoStartSignal;
    onAutoStartHandled?.();
    if (!isStreaming) void handleStart();
  }, [autoStartSignal, onAutoStartHandled, serial, isStreaming, handleStart]);

  const handleTogglePause = async () => {
    if (!isStreaming || typeof setVcamPaused !== "function") return;
    try {
      const next = await setVcamPaused(!vcamStatus?.paused);
      setVcamStatus(next);
    } catch (e) {
      setError(String(e));
    }
  };

  const handleToggleTorch = () => {
    const next = !camera.torch;
    editMode("camera", { torch: next });
    if (serial && isStreaming) {
      const target = activeCameraSession?.serial ?? serial;
      void sendCameraShortcut(target, next ? "torch_on" : "torch_off").catch((e) =>
        setError(String(e)),
      );
    }
  };

  const handleSetupVcam = async () => {
    if (typeof registerVcam !== "function") return;
    setSettingUp(true);
    setError(null);
    try {
      setVcamStatus(await registerVcam());
    } catch (e) {
      setError(String(e));
    } finally {
      setSettingUp(false);
    }
  };

  const handleToggleTest = async () => {
    if (typeof startVcamTest !== "function" || typeof stopVcam !== "function") return;
    setError(null);
    try {
      if (isTesting) {
        setVcamStatus(await stopVcam());
      } else {
        setVcamStatus(await startVcamTest());
      }
    } catch (e) {
      setError(String(e));
    }
  };

  const selectedCamera =
    cameras.find((c) => c.id === camera.cameraId) ??
    cameras.find((c) => c.facing === camera.facing) ??
    null;

  // Only a list that says "no" hides the switch: over `adb` nothing is said.
  const hasTorch = selectedCamera?.torch !== false;

  const resolutionOptions = (() => {
    const rawSizes = selectedCamera?.sizes ?? [];
    const curated = rawSizes.filter((s) => CURATED_WEBCAM_SIZES.has(s));
    const filtered =
      curated.length > 0
        ? curated
        : rawSizes.filter((s) => {
            const dims = parseSizePixels(s);
            return dims !== null && dims[0] <= 1920 && dims[1] >= 480;
          });
    if (filtered.length === 0) return RESOLUTIONS;
    const unique = Array.from(new Set(filtered)).sort((a, b) => {
      const da = parseSizePixels(a) ?? [0, 0];
      const db = parseSizePixels(b) ?? [0, 0];
      return db[0] * db[1] - da[0] * da[1];
    });
    return unique.map((value) => ({ value, label: formatResolutionLabel(value) }));
  })();

  const fpsOptions = (() => {
    const rawFps = (selectedCamera?.fps ?? []).filter((f) => f >= 15);
    // 60 that only a high-speed session gives is offered for those sizes alone.
    if (selectedCamera?.highSpeed?.includes(camera.size)) rawFps.push(60);
    if (rawFps.length === 0) return [30, 60];
    return Array.from(new Set(rawFps)).sort((a, b) => a - b);
  })();

  useEffect(() => {
    if (!selectedCamera) return;
    const patch: Partial<typeof camera> = {};
    if (
      resolutionOptions.length > 0 &&
      !resolutionOptions.some((r) => r.value === camera.size)
    ) {
      const preferred =
        resolutionOptions.find((r) => r.value === "1280x720")?.value ??
        resolutionOptions[0].value;
      patch.size = preferred;
    }
    if (fpsOptions.length > 0 && !fpsOptions.includes(camera.fps)) {
      const le30 = fpsOptions.filter((f) => f <= 30);
      patch.fps = fpsOptions.includes(30)
        ? 30
        : le30.length > 0
          ? le30[le30.length - 1]
          : fpsOptions[0];
    }
    if (!hasTorch && camera.torch) patch.torch = false;
    if (Object.keys(patch).length > 0) {
      editMode("camera", patch);
    }
  }, [selectedCamera, resolutionOptions, fpsOptions, camera.size, camera.fps, camera.torch, hasTorch]);

  const lensValue =
    cameras.length > 0 && cameras.some((c) => c.id === camera.cameraId)
      ? `id:${camera.cameraId}`
      : `facing:${camera.facing}`;

  const applyStreamSetting = useCallback(
    (patch: Partial<typeof camera>) => {
      const next = { ...camera, ...patch };
      editMode("camera", patch);
      if (isStreaming && typeof updateVcamSettings === "function") {
        void updateVcamSettings(toCameraSettings(next)).catch((e) =>
          setError(String(e)),
        );
      }
    },
    [camera, isStreaming],
  );

  const handleCapture = async () => {
    if (!isStreaming || capturing || typeof captureVcamPhoto !== "function") return;
    setCapturing(true);
    setError(null);
    try {
      const savedPath = await captureVcamPhoto();
      setSavedPhotoPath(savedPath);
      logActivity({
        kind: "camera",
        title: "Captured Camera Studio photo",
        detail: savedPath,
        deviceId,
      });
    } catch (e) {
      setError(String(e));
    } finally {
      setCapturing(false);
    }
  };

  const handleLensChange = (val: string) => {
    if (val.startsWith("id:")) {
      const id = val.slice(3);
      const found = cameras.find((c) => c.id === id);
      applyStreamSetting({
        cameraId: id,
        facing: found?.facing === "front" ? "front" : "back",
      });
    } else {
      const facing = val === "facing:front" ? "front" : "back";
      applyStreamSetting({ cameraId: "", facing });
    }
  };

  const displayError = error ?? vcamStatus?.lastError ?? null;
  const canDragPan = camera.fitMode === "fill" || camera.zoom > 1.01;

  return (
    <div className="grid grid-cols-1 gap-4 lg:grid-cols-[minmax(0,1fr)_272px]">
      {/* Left column: 16:9 Live Preview Stage + Action Bar + VCam Status */}
      <div className="space-y-3">
        <div
          onPointerDown={(e) => {
            if (!canDragPan) return;
            const rect = e.currentTarget.getBoundingClientRect();
            e.currentTarget.setPointerCapture(e.pointerId);
            dragRef.current = {
              x: e.clientX,
              y: e.clientY,
              panX: camera.panX,
              panY: camera.panY,
              w: rect.width || 1,
              h: rect.height || 1,
            };
          }}
          onPointerMove={(e) => {
            if (!dragRef.current) return;
            const dx = (e.clientX - dragRef.current.x) / (dragRef.current.w * 0.5);
            const dy = (e.clientY - dragRef.current.y) / (dragRef.current.h * 0.5);
            const panX = Number(Math.min(1, Math.max(-1, dragRef.current.panX - dx)).toFixed(2));
            const panY = Number(Math.min(1, Math.max(-1, dragRef.current.panY - dy)).toFixed(2));
            pushLiveFraming({ panX, panY });
          }}
          onPointerUp={() => {
            dragRef.current = null;
          }}
          onDoubleClick={() => pushLiveFraming({ panX: 0, panY: 0 })}
          title={canDragPan ? "Drag to pan crop · Double-click to center" : undefined}
          className={`relative aspect-video w-full overflow-hidden rounded-xl border border-ink-700 bg-ink-950 select-none ${
            canDragPan ? "cursor-grab active:cursor-grabbing" : ""
          }`}
        >
          <canvas
            ref={canvasRef}
            role="img"
            aria-label="AnyLeap Camera live preview"
            className={`h-full w-full object-contain ${hasPicture && !waiting && !cameraTaken ? "" : "hidden"}`}
          />
          {waiting ? (
            <div className="flex h-full w-full flex-col items-center justify-center gap-2 px-6 text-center">
              <Loader2 className="h-6 w-6 animate-spin text-gold-400" aria-hidden="true" />
              <p role="status" className="text-xs font-medium text-text-strong">
                Tap <strong>Start camera</strong> in the notification on {deviceName ?? "the phone"}
              </p>
              <p className="text-[11px] text-text-muted">The phone waits one minute for the tap.</p>
              <button
                type="button"
                disabled={busy}
                // The stage drags to pan; this button must not start a drag.
                onPointerDown={(e) => e.stopPropagation()}
                onClick={() => void handleStop()}
                className="btn-tactile min-h-9 cursor-pointer rounded-lg border border-ink-700 bg-ink-900 px-4 text-xs font-medium text-text-strong hover:border-text-muted disabled:opacity-50"
              >
                Cancel
              </button>
            </div>
          ) : cameraTaken ? (
            <div className="flex h-full w-full flex-col items-center justify-center gap-2 px-6 text-center">
              <Loader2 className="h-6 w-6 animate-spin text-gold-400" aria-hidden="true" />
              <p role="status" className="text-xs font-medium text-text-strong">
                The phone is using its camera. The picture comes back by itself.
              </p>
            </div>
          ) : hasPicture ? null : (
            <div className="flex h-full w-full flex-col items-center justify-center gap-2 px-6 text-center">
              <Camera className="h-8 w-8 text-ink-600" aria-hidden="true" />
              <p className="text-xs font-medium text-text-strong">
                {isTesting
                  ? "Virtual camera test card active"
                  : isStreaming
                    ? "Connecting to phone camera..."
                    : serial
                      ? `Ready to stream ${deviceName ?? serial}`
                      : "Connect a phone to start Camera Studio"}
              </p>
              <p className="text-[11px] text-text-muted">
                {isTesting
                  ? 'Select "AnyLeap Camera" in Windows Camera or your video-call app to verify.'
                  : "What you frame here is sent directly to AnyLeap Camera."}
              </p>
            </div>
          )}

          {/* Top status pills */}
          <div className="pointer-events-none absolute inset-x-2.5 top-2.5 flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-1.5">
              <span
                role="status"
                aria-live="polite"
                className={`inline-flex items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-[10px] font-semibold ${
                  trouble
                    ? trouble.badge === "ERROR"
                      ? "border-status-danger/50 bg-ink-950/90 text-status-danger"
                      : "border-status-warning/50 bg-ink-950/90 text-status-warning"
                    : vcamStatus?.paused
                    ? "border-gold-400/50 bg-ink-950/90 text-gold-400"
                    : isStreaming
                      ? "border-status-success/50 bg-ink-950/90 text-status-success"
                      : isTesting
                        ? "border-mist-300/40 bg-ink-950/90 text-mist-300"
                        : "border-ink-700 bg-ink-950/90 text-text-muted"
                }`}
              >
                <span
                  className={`h-1.5 w-1.5 rounded-full ${
                    trouble
                      ? trouble.dot
                      : vcamStatus?.paused
                      ? "bg-gold-400"
                      : isStreaming
                        ? "bg-status-success"
                        : isTesting
                          ? "bg-mist-300"
                          : "bg-ink-600"
                  }`}
                />
                {trouble
                  ? trouble.badge
                  : vcamStatus?.paused
                  ? "PAUSED"
                  : isStreaming
                    ? `LIVE · ${camera.size.split("x")[1] ?? "720"}p${loweredFps ?? camera.fps}`
                    : isTesting
                      ? "TEST CARD"
                      : "STANDBY"}
              </span>

              {vcamStatus?.inUse && (
                <span
                  role="status"
                  aria-live="polite"
                  className="inline-flex items-center gap-1 rounded-full border border-status-success/50 bg-ink-950/90 px-2.5 py-0.5 text-[10px] font-semibold text-status-success"
                >
                  <Video className="h-3 w-3" aria-hidden="true" />
                  <span>In use ({vcamStatus.consumerCount})</span>
                </span>
              )}
            </div>

            {vcamStatus?.enumerable && (
              <span className="inline-flex items-center gap-1 rounded-full border border-status-success/40 bg-ink-950/90 px-2 py-0.5 text-[10px] font-medium text-status-success">
                <CheckCircle2 className="h-3 w-3" aria-hidden="true" />
                <span>Visible to Windows</span>
              </span>
            )}
          </div>
        </div>

        {loweredFps !== null && (
          <div
            role="status"
            className="rounded-lg border border-status-warning/50 bg-ink-900 px-3 py-2 text-xs text-status-warning"
          >
            The phone could not record at 60 frames a second, so the picture runs at {loweredFps}.
          </div>
        )}

        {displayError && (
          <div
            role="alert"
            className="rounded-lg border border-status-danger/40 bg-status-danger-bg px-3 py-2 text-xs text-status-danger"
          >
            {displayError}
          </div>
        )}

        {savedPhotoPath && (
          <div
            role="status"
            aria-live="polite"
            className="flex items-center justify-between gap-2 rounded-lg border border-status-success/40 bg-ink-900 px-3 py-2 text-xs text-status-success"
          >
            <span className="truncate">Saved photo: {savedPhotoPath}</span>
            <button
              type="button"
              onClick={() => setSavedPhotoPath(null)}
              className="cursor-pointer text-[11px] text-text-muted hover:text-text-strong"
            >
              Dismiss
            </button>
          </div>
        )}

        {/* Primary Action Bar */}
        <div className="flex flex-wrap items-center gap-2 rounded-xl border border-ink-700 bg-ink-900 p-2.5">
          {isStreaming ? (
            <button
              type="button"
              disabled={busy}
              onClick={() => void handleStop()}
              className="btn-tactile inline-flex min-h-9 flex-1 cursor-pointer items-center justify-center gap-1.5 rounded-lg bg-status-danger-solid px-3 text-xs font-semibold text-text-strong transition-opacity duration-150 hover:opacity-90 disabled:opacity-50"
            >
              <Square className="h-3.5 w-3.5 fill-current" aria-hidden="true" />
              <span>Stop Camera</span>
            </button>
          ) : (
            <button
              type="button"
              disabled={busy || !serial}
              onClick={() => void handleStart()}
              className="btn-tactile inline-flex min-h-9 flex-1 cursor-pointer items-center justify-center gap-1.5 rounded-lg bg-gold-400 px-3 text-xs font-semibold text-ink-950 transition-colors duration-150 hover:bg-gold-600 disabled:cursor-not-allowed disabled:opacity-40"
            >
              {busy ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
              ) : (
                <Play className="h-3.5 w-3.5 fill-current" aria-hidden="true" />
              )}
              <span>Start Camera</span>
            </button>
          )}

          <button
            type="button"
            disabled={!running || capturing}
            onClick={() => void handleCapture()}
            className="btn-tactile inline-flex min-h-9 cursor-pointer items-center gap-1.5 rounded-lg border border-ink-700 bg-ink-950 px-3 text-xs font-medium text-text transition-colors duration-150 hover:text-text-strong disabled:cursor-not-allowed disabled:opacity-40"
          >
            <Camera className="h-3.5 w-3.5" aria-hidden="true" />
            <span>{capturing ? "Saving..." : "Capture"}</span>
          </button>

          <button
            type="button"
            // Resume stays reachable while the picture is away.
            disabled={!running && !(isStreaming && vcamStatus?.paused)}
            aria-pressed={!!vcamStatus?.paused}
            onClick={() => void handleTogglePause()}
            className={`btn-tactile inline-flex min-h-9 cursor-pointer items-center gap-1.5 rounded-lg border px-3 text-xs font-medium transition-colors duration-150 disabled:cursor-not-allowed disabled:opacity-40 ${
              vcamStatus?.paused
                ? "border-gold-400 bg-gold-400/15 text-gold-400"
                : "border-ink-700 bg-ink-950 text-text hover:text-text-strong"
            }`}
          >
            <Pause className="h-3.5 w-3.5" aria-hidden="true" />
            <span>{vcamStatus?.paused ? "Resume" : "Pause"}</span>
          </button>

          {hasTorch && (
          <button
            type="button"
            aria-pressed={camera.torch}
            onClick={handleToggleTorch}
            className={`btn-tactile inline-flex min-h-9 cursor-pointer items-center gap-1.5 rounded-lg border px-2.5 text-xs font-medium transition-colors duration-150 ${
              camera.torch
                ? "border-gold-400 bg-gold-400/15 text-gold-400"
                : "border-ink-700 bg-ink-950 text-text hover:text-text-strong"
            }`}
          >
            <Zap className="h-3.5 w-3.5" aria-hidden="true" />
            <span>Torch</span>
          </button>
          )}

          {!overLink && (
            <button
              type="button"
              aria-pressed={camera.playAudio}
              onClick={() => applyStreamSetting({ playAudio: !camera.playAudio })}
              className={`btn-tactile inline-flex min-h-9 cursor-pointer items-center gap-1.5 rounded-lg border px-2.5 text-xs font-medium transition-colors duration-150 ${
                camera.playAudio
                  ? "border-gold-400 bg-gold-400/15 text-gold-400"
                  : "border-ink-700 bg-ink-950 text-text hover:text-text-strong"
              }`}
            >
              {camera.playAudio ? (
                <Mic className="h-3.5 w-3.5" aria-hidden="true" />
              ) : (
                <MicOff className="h-3.5 w-3.5" aria-hidden="true" />
              )}
              <span>Mic</span>
            </button>
          )}
        </div>

        {/* Virtual Camera Readiness & Verification Strip */}
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-ink-700 bg-ink-900 px-3 py-2.5 text-xs">
          {vcamStatus === null ? (
            <span className="text-text-muted">Checking virtual camera status...</span>
          ) : !vcamStatus.supported ? (
            <span className="text-text-muted">
              {overLink
                ? "The camera of a phone without Wireless Debugging needs Windows 11."
                : "Windows 10 mode: uses preview window + external virtual-camera app."}
            </span>
          ) : vcamStatus.registered ? (
            <>
              <div className="flex items-center gap-2">
                <CheckCircle2 className="h-3.5 w-3.5 text-status-success" aria-hidden="true" />
                <span className="font-medium text-text-strong">AnyLeap Camera ready</span>
                <span className="text-[11px] text-text-muted">
                  {vcamStatus.active
                    ? vcamStatus.enumerable
                      ? "Detected by Windows"
                      : "Starting device..."
                    : "Start or Test to expose in apps"}
                </span>
              </div>
              <div className="flex items-center gap-1.5">
                <button
                  type="button"
                  disabled={isStreaming}
                  onClick={() => void handleToggleTest()}
                  className="btn-tactile min-h-7 cursor-pointer rounded border border-ink-700 bg-ink-950 px-2.5 text-[11px] font-medium text-text hover:text-text-strong disabled:opacity-40"
                >
                  {isTesting ? "Stop test" : "Test camera"}
                </button>
                <button
                  type="button"
                  disabled={settingUp}
                  onClick={() => void handleSetupVcam()}
                  className="btn-tactile min-h-7 cursor-pointer rounded border border-ink-700 bg-ink-950 px-2.5 text-[11px] font-medium text-text-muted hover:text-text-strong disabled:opacity-40"
                >
                  {settingUp ? "Updating..." : "Reinstall"}
                </button>
              </div>
            </>
          ) : (
            <>
              <div className="space-y-0.5">
                <p className="font-medium text-gold-400">Virtual camera setup needed</p>
                <p className="text-[11px] text-text-muted">
                  Registers &ldquo;AnyLeap Camera&rdquo; with Windows once (UAC).
                </p>
              </div>
              <button
                type="button"
                disabled={settingUp}
                onClick={() => void handleSetupVcam()}
                className="btn-tactile min-h-8 cursor-pointer rounded-md bg-gold-400 px-3 text-[11px] font-semibold text-ink-950 hover:bg-gold-600 disabled:opacity-50"
              >
                {settingUp ? "Setting up..." : "Set up virtual camera"}
              </button>
            </>
          )}
        </div>
      </div>

      {/* Right column: Camera & Live Framing Controls (auto-saved) */}
      <div className="space-y-3 rounded-xl border border-ink-700 bg-ink-900 p-3.5">
        <div className="space-y-1.5">
          <div className="flex items-center justify-between">
            <label htmlFor="vcam-lens" className="text-[11px] font-semibold uppercase tracking-wider text-text-muted">
              Camera Lens
            </label>
            <button
              type="button"
              aria-label="Refresh lenses"
              disabled={!serial || loadingLenses}
              onClick={() => fetchLenses(true)}
              className="btn-tactile rounded p-1 text-text-muted hover:bg-ink-800 hover:text-text-strong disabled:opacity-40"
            >
              <RefreshCw className={`h-3 w-3 ${loadingLenses ? "animate-spin" : ""}`} aria-hidden="true" />
            </button>
          </div>
          <select
            id="vcam-lens"
            aria-label="Camera Lens"
            className={selectClass}
            value={lensValue}
            onChange={(e) => handleLensChange(e.target.value)}
          >
            {cameras.length > 0 ? (
              cameras.map((cam) => (
                <option key={cam.id} value={`id:${cam.id}`} className={optionClass}>
                  {lensLabel(cam)}
                </option>
              ))
            ) : (
              <>
                <option value="facing:back" className={optionClass}>
                  Back Camera (Default)
                </option>
                <option value="facing:front" className={optionClass}>
                  Front Camera
                </option>
              </>
            )}
          </select>
        </div>

        <div className="space-y-1.5">
          <div className="grid grid-cols-2 gap-2">
            <div className="space-y-1">
              <label htmlFor="vcam-res" className="text-[11px] font-medium text-text-muted">
                Resolution
              </label>
              <select
                id="vcam-res"
                aria-label="Resolution"
                className={selectClass}
                value={camera.size}
                onChange={(e) => applyStreamSetting({ size: e.target.value })}
              >
                {resolutionOptions.map((r) => (
                  <option key={r.value} value={r.value} className={optionClass}>
                    {r.label}
                  </option>
                ))}
              </select>
            </div>

            <div className="space-y-1">
              <label htmlFor="vcam-fps" className="text-[11px] font-medium text-text-muted">
                Frame Rate
              </label>
              <select
                id="vcam-fps"
                aria-label="Frame Rate"
                className={selectClass}
                value={camera.fps}
                onChange={(e) => applyStreamSetting({ fps: Number(e.target.value) })}
              >
                {fpsOptions.map((f) => (
                  <option key={f} value={f} className={optionClass}>
                    {f} FPS
                  </option>
                ))}
              </select>
            </div>
          </div>
          <p className="text-[10px] leading-snug text-text-muted">
            720p recommended for video calls; 1080p gives sharper live zoom &amp; crop.
          </p>
        </div>

        <div className="space-y-1">
          <span className="text-[11px] font-medium text-text-muted">Bitrate</span>
          <div role="radiogroup" aria-label="Bitrate" className="grid grid-cols-3 gap-1 rounded-lg border border-ink-700 bg-ink-950 p-1">
            {(["low", "balanced", "high"] as CameraBitrate[]).map((b) => {
              const active = camera.bitrate === b;
              return (
                <button
                  key={b}
                  type="button"
                  role="radio"
                  aria-checked={active}
                  onClick={() => applyStreamSetting({ bitrate: b })}
                  className={`cursor-pointer rounded py-1 text-[11px] font-medium capitalize transition-colors duration-150 ${
                    active ? "bg-gold-400 text-ink-950" : "text-text-muted hover:text-text-strong"
                  }`}
                >
                  {b}
                </button>
              );
            })}
          </div>
        </div>

        <div className="border-t border-ink-700 pt-3 space-y-2.5">
          <div className="flex items-center justify-between">
            <span className="text-[11px] font-semibold uppercase tracking-wider text-text-muted">
              Live Framing
            </span>
            <button
              type="button"
              onClick={() =>
                pushLiveFraming({
                  rotationDeg: 0,
                  mirrorHorizontal: false,
                  fitMode: "fill",
                  zoom: 1,
                  panX: 0,
                  panY: 0,
                })
              }
              className="btn-tactile cursor-pointer text-[11px] font-medium text-gold-400 hover:text-gold-600"
            >
              Reset framing
            </button>
          </div>

          <div
            role="radiogroup"
            aria-label="Aspect framing"
            className="grid grid-cols-2 gap-1 rounded-lg border border-ink-700 bg-ink-950 p-1"
          >
            {(
              [
                { id: "fill", label: "Fill (16:9 Crop)" },
                { id: "fit", label: "Fit (Letterbox)" },
              ] as const
            ).map((opt) => {
              const active = camera.fitMode === opt.id;
              return (
                <button
                  key={opt.id}
                  type="button"
                  role="radio"
                  aria-checked={active}
                  onClick={() => pushLiveFraming({ fitMode: opt.id, panX: 0, panY: 0 })}
                  className={`cursor-pointer rounded py-1 text-[11px] font-medium transition-colors duration-150 ${
                    active ? "bg-gold-400 text-ink-950" : "text-text-muted hover:text-text-strong"
                  }`}
                >
                  {opt.label}
                </button>
              );
            })}
          </div>

          <div className="flex items-center gap-1.5">
            <button
              type="button"
              aria-label="Rotate counter-clockwise"
              onClick={() =>
                pushLiveFraming({
                  rotationDeg: ((camera.rotationDeg + 270) % 360) as 0 | 90 | 180 | 270,
                })
              }
              className="btn-tactile inline-flex min-h-8 flex-1 cursor-pointer items-center justify-center gap-1 rounded-md border border-ink-700 bg-ink-950 text-[11px] font-medium text-text hover:text-text-strong"
            >
              <RotateCcw className="h-3.5 w-3.5" aria-hidden="true" />
              <span>90°</span>
            </button>
            <span className="min-w-9 text-center font-mono text-[11px] text-text-muted">
              {camera.rotationDeg}°
            </span>
            <button
              type="button"
              aria-label="Rotate clockwise"
              onClick={() =>
                pushLiveFraming({
                  rotationDeg: ((camera.rotationDeg + 90) % 360) as 0 | 90 | 180 | 270,
                })
              }
              className="btn-tactile inline-flex min-h-8 flex-1 cursor-pointer items-center justify-center gap-1 rounded-md border border-ink-700 bg-ink-950 text-[11px] font-medium text-text hover:text-text-strong"
            >
              <RotateCw className="h-3.5 w-3.5" aria-hidden="true" />
              <span>90°</span>
            </button>
            <button
              type="button"
              aria-label="Flip horizontal"
              aria-pressed={camera.mirrorHorizontal}
              onClick={() => pushLiveFraming({ mirrorHorizontal: !camera.mirrorHorizontal })}
              className={`btn-tactile inline-flex min-h-8 cursor-pointer items-center gap-1 rounded-md border px-2.5 text-[11px] font-medium transition-colors duration-150 ${
                camera.mirrorHorizontal
                  ? "border-gold-400 bg-gold-400/15 text-gold-400"
                  : "border-ink-700 bg-ink-950 text-text hover:text-text-strong"
              }`}
            >
              <FlipHorizontal2 className="h-3.5 w-3.5" aria-hidden="true" />
              <span>Flip</span>
            </button>
          </div>

          <div className="space-y-1">
            <div className="flex items-center justify-between text-[11px]">
              <label htmlFor="vcam-zoom" className="text-text-muted">
                Zoom
              </label>
              <span className="font-mono text-text-strong">{camera.zoom.toFixed(1)}x</span>
            </div>
            <input
              id="vcam-zoom"
              aria-label="Zoom"
              type="range"
              min={1}
              max={3}
              step={0.1}
              value={camera.zoom}
              onChange={(e) => pushLiveFraming({ zoom: Number(e.target.value) })}
              className="w-full accent-gold-400"
            />
          </div>
        </div>
      </div>
    </div>
  );
}
