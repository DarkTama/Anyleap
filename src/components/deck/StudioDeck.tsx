import { useId, useState, useMemo, type ReactNode } from "react";
import {
  Play,
  Square,
  Sparkles,
  EyeOff,
  Sun,
  MousePointer2,
  Layers,
  History,
} from "lucide-react";
import { useAppStore } from "@/store/useAppStore";
import { editMode, resolveSelectedLaunchSettings } from "@/lib/modeActions";
import { logActivity, useActivityStore } from "@/stores/activityStore";
import {
  startMirror,
  stopMirror,
  getSystemResolution,
  resetDeviceDisplay,
} from "@/lib/tauri";
import {
  findSessionForDevice,
  isCompanionSerial,
  isWifiSerial,
  parseHostPort,
  resolveDeviceNickname,
  resolveDeviceTarget,
  adbActionMessage,
  isReconnected,
} from "@/lib/deviceStatus";
import { adbErrorDeduper, surfaceAdbError } from "@/lib/adbError";
import {
  reconnectSavedDevice,
  refreshAndReconnectDevices,
  repairKeyFor,
} from "@/lib/deviceSync";
import { DeviceRack } from "./DeviceRack";
import { DeviceHeroCard } from "./DeviceHeroCard";
import { LaunchMatrix } from "./LaunchMatrix";
import { DpiVisualizer } from "./DpiVisualizer";
import { ActivityTabPanel, isFailedActivity } from "./TimelinePanel";
import { usePhoneHubStore } from "@/stores/phoneHubStore";
import { CameraStudioPanel } from "@/components/CameraStudioPanel";
import { CompanionPanel } from "./CompanionStatus";
import type { DeviceInfo, SavedDevice } from "@/lib/types";

type DeckSectionTab = "presets" | "activity";

function DeckToggle({
  icon,
  title,
  hint,
  checked,
  onChange,
}: {
  icon: ReactNode;
  title: string;
  hint: string;
  checked: boolean;
  onChange: (v: boolean) => void;
}) {
  const id = useId();
  return (
    <div className="flex items-center justify-between rounded-xl border border-ink-700 bg-ink-900 p-3">
      <div>
        <div className="flex items-center gap-1.5">
          {icon}
          <span id={`${id}-label`} className="text-xs font-semibold text-text-strong">
            {title}
          </span>
        </div>
        <p id={`${id}-hint`} className="mt-0.5 text-[10px] text-text-muted">
          {hint}
        </p>
      </div>
      <button
        type="button"
        role="switch"
        aria-checked={checked}
        aria-labelledby={`${id}-label`}
        aria-describedby={`${id}-hint`}
        onClick={() => onChange(!checked)}
        className={`btn-tactile relative inline-flex h-4.5 w-8 shrink-0 cursor-pointer rounded-full border-2 border-transparent ${
          checked ? "bg-gold-400" : "bg-ink-800"
        }`}
      >
        <span
          className={`pointer-events-none inline-block h-3.5 w-3.5 rounded-full transition-transform duration-150 ease-out ${
            checked ? "translate-x-3.5 bg-ink-950" : "translate-x-0 bg-text-muted"
          }`}
        />
      </button>
    </div>
  );
}

interface StudioDeckProps {
  onOpenPair?: () => void;
  onViewPhoneDetails?: (serial: string) => void;
}

export function StudioDeck({ onOpenPair, onViewPhoneDetails }: StudioDeckProps) {
  const devices = useAppStore((s) => s.devices);
  const savedDevices = useAppStore((s) => s.savedDevices);
  const sessions = useAppStore((s) => s.sessions);
  const flexSettings = useAppStore((s) => s.modeDefaults.flex);
  const mirrorSettings = useAppStore((s) => s.modeDefaults.mirror);
  const setError = useAppStore((s) => s.setError);
  const nicknames = useAppStore((s) => s.nicknames);
  const selectedSerial = useAppStore((s) => s.selectedSerial);
  const setSelectedSerial = useAppStore((s) => s.setSelectedSerial);
  const currentMode = useAppStore((s) => s.currentMode);
  const setCurrentMode = useAppStore((s) => s.setCurrentMode);
  const batteryMap = useAppStore((s) => s.batteryMap);
  const repairNeeded = useAppStore((s) => s.repairNeeded);
  const reconnectingMap = useAppStore((s) => s.reconnecting);
  const activities = useActivityStore((s) => s.activities);
  const overviewBySerial = usePhoneHubStore((s) => s.overviewsBySerial);

  const [refreshing, setRefreshing] = useState(false);
  const [reconnecting, setReconnecting] = useState(false);
  const [launching, setLaunching] = useState(false);
  const [cameraAutoStartTick, setCameraAutoStartTick] = useState(0);
  const [sectionTab, setSectionTab] = useState<DeckSectionTab>("presets");

  const failedActivityCount = useMemo(
    () => activities.filter(isFailedActivity).length,
    [activities],
  );

  const handleViewPhoneDetails = (serial: string) => {
    setSelectedSerial(serial);
    if (onViewPhoneDetails) {
      onViewPhoneDetails(serial);
      return;
    }
    window.dispatchEvent(
      new CustomEvent("anyleap:navigate-phone-overview", { detail: { serial } }),
    );
  };

  // Active target device resolution grouped by hardware serial
  const resolved = useMemo(
    () => resolveDeviceTarget(selectedSerial, devices, savedDevices),
    [selectedSerial, devices, savedDevices],
  );
  const activeSerial = resolved.activeSerial;
  const activeDevice: DeviceInfo | SavedDevice | null =
    resolved.device ?? resolved.saved ?? null;

  const activeSession = useMemo(
    () =>
      findSessionForDevice(
        { device: resolved.device, saved: resolved.saved, serial: activeSerial },
        sessions,
      ) ?? null,
    [resolved.device, resolved.saved, activeSerial, sessions],
  );

  const isLive = resolved.isLive;
  const isWireless = resolved.isWireless;
  const targetRepairKey = repairKeyFor({
    device: resolved.device,
    saved: resolved.saved,
    serial: activeSerial,
  });
  const repairMessage =
    !isLive && targetRepairKey
      ? repairNeeded[targetRepairKey] ??
        (resolved.saved?.id ? repairNeeded[resolved.saved.id] : undefined) ??
        null
      : null;

  // Parse current DPI from flexDisplaySize or fallback to 160
  const currentDpi = useMemo(() => {
    const raw = flexSettings.flexDisplaySize || "";
    const m = raw.match(/\/(\d+)/);
    return m ? Number.parseInt(m[1], 10) : 160;
  }, [flexSettings.flexDisplaySize]);

  const handleDpiChange = (newDpi: number) => {
    const raw = flexSettings.flexDisplaySize || "";
    const slashIdx = raw.indexOf("/");
    const baseRes = slashIdx !== -1 ? raw.slice(0, slashIdx) : raw || "1920x1080";
    editMode("flex", { flexDisplaySize: `${baseRes}/${newDpi}` });
  };

  const handleSetPCResolution = async () => {
    try {
      const [w, h] = await getSystemResolution();
      editMode("flex", { flexDisplaySize: `${w}x${h}/${currentDpi}` });
    } catch (e) {
      setError(String(e));
    }
  };

  const handleRefresh = async () => {
    setRefreshing(true);
    setError(null);
    adbErrorDeduper.reset();
    try {
      await refreshAndReconnectDevices({ silentRepair: true, force: true });
    } catch (e) {
      surfaceAdbError(e, setError);
    } finally {
      setRefreshing(false);
    }
  };

  const handlePrimaryLaunch = async () => {
    if (!activeSerial || currentMode === "camera") return;

    setLaunching(true);
    setError(null);

    try {
      if (activeSession) {
        await stopMirror(activeSession.id);
        return;
      }

      let targetSerial = activeSerial;
      if (!isLive && resolved.saved) {
        const res = await reconnectSavedDevice(resolved.saved, { silent: false });
        if (!isReconnected(res)) {
          return;
        }
        if (res.serial) {
          targetSerial = res.serial;
        }
        logActivity({
          kind: "device",
          title: `Connected ${resolved.saved.label || targetSerial}`,
          detail: targetSerial,
          deviceId: resolved.hwSerial ?? undefined,
        });
      }

      try {
        await startMirror(targetSerial, resolveSelectedLaunchSettings());
      } catch (launchErr) {
        if (resolved.saved && isWifiSerial(targetSerial)) {
          const res = await reconnectSavedDevice(resolved.saved, { silent: false });
          if (isReconnected(res) && res.serial) {
            await startMirror(res.serial, resolveSelectedLaunchSettings());
            return;
          }
          if (!isReconnected(res)) {
            return;
          }
        }
        throw launchErr;
      }
    } catch (e) {
      const msg = adbActionMessage(e, activeSerial);
      setError(msg);
      logActivity({
        kind: "mirror",
        title: `Failed to start mirror`,
        detail: msg,
        deviceId: resolved.hwSerial ?? undefined,
      });
    } finally {
      setLaunching(false);
    }
  };

  const handleReconnect = async () => {
    if (!activeSerial && !resolved.saved) return;
    setReconnecting(true);
    setError(null);
    try {
      const parsed = activeSerial ? parseHostPort(activeSerial) : null;
      const savedTarget: SavedDevice | null =
        resolved.saved ??
        (parsed
          ? {
              id: resolved.hwSerial ?? activeSerial!,
              hw_serial: resolved.hwSerial ?? undefined,
              label: activeSerial!,
              host: parsed.host,
              port: parsed.port,
              lastSerial: activeSerial!,
            }
          : activeSerial && resolved.hwSerial && isWifiSerial(activeSerial)
            ? {
                id: resolved.hwSerial,
                hw_serial: resolved.hwSerial,
                label: activeSerial,
                host: "",
                port: 0,
                lastSerial: activeSerial,
              }
            : null);
      if (!savedTarget) return;

      const res = await reconnectSavedDevice(savedTarget, { silent: false });
      if (isReconnected(res)) {
        const nextSerial = res.serial ?? activeSerial;
        if (nextSerial) setSelectedSerial(nextSerial);
        logActivity({
          kind: "device",
          title: `Reconnected ${savedTarget.label || nextSerial || savedTarget.host}`,
          detail: nextSerial ?? undefined,
          deviceId: res.hwSerial ?? resolved.hwSerial ?? undefined,
        });
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setReconnecting(false);
    }
  };

  // The Companion's own values are keyed by its entry's serial.
  const entrySerial = resolved.device?.serial ?? activeSerial;
  // SPEC-35: never seen over adb (or never saved) and not on adb now: no adb controls.
  const companionOnly = Boolean(
    resolved.device && !resolved.saved && isCompanionSerial(resolved.device.serial),
  );

  // A phone only the Companion reaches is asked by its stand-in serial: a saved phone's
  // adb address leads nowhere then.
  const cameraSerial =
    resolved.device && isCompanionSerial(resolved.device.serial)
      ? resolved.device.serial
      : activeSerial;
  const companionCamera = resolved.device?.companion;
  // Kept while a session runs, so that Stop stays when the link drops for a moment.
  const showCompanionCamera = Boolean(
    companionCamera?.camera || sessions.some((s) => s.mode === "camera" && s.serial === cameraSerial),
  );

  const targetDisplayName = resolved.device
    ? resolved.device.companion?.name ||
      resolved.device.model || resolved.device.product || resolved.device.serial
    : resolved.saved
      ? resolved.saved.label ||
        resolved.saved.lastSerial ||
        `${resolved.saved.host}:${resolved.saved.port}`
      : "No Device Selected";

  const targetNickname = activeDevice
    ? resolveDeviceNickname(nicknames, {
        serial: activeSerial ?? undefined,
        device: resolved.device ?? undefined,
        saved: resolved.saved ?? undefined,
      })
    : undefined;

  return (
    <div className="flex h-full w-full overflow-hidden select-none bg-ink-950">
      {/* Left Column: Device Hardware Rack */}
      <DeviceRack
        selectedSerial={activeSerial}
        onSelectDevice={(serial) => setSelectedSerial(serial)}
        onOpenPair={onOpenPair}
        onLaunchCamera={(serial) => {
          setSelectedSerial(serial);
          setCurrentMode("camera");
          setCameraAutoStartTick((t) => t + 1);
        }}
      />

      {/* Right Column: Connect & Mirror Workbench */}
      {companionOnly && resolved.device ? (
        <div className="flex flex-1 min-w-0 flex-col overflow-y-auto bg-ink-950 p-5 space-y-4">
          <div className="flex flex-wrap items-center gap-3">
            <div className="min-w-0 flex-1">
              <h2 className="truncate text-sm font-semibold text-text-strong">
                {targetDisplayName}
              </h2>
              <p className="truncate text-[11px] text-text-muted">{resolved.device.model}</p>
            </div>
            <button
              type="button"
              onClick={() => handleViewPhoneDetails(resolved.device!.serial)}
              className="btn-tactile rounded-lg border border-ink-700 bg-ink-800 px-2.5 py-1.5 text-xs font-medium text-text hover:border-text-muted hover:text-text-strong cursor-pointer"
            >
              View phone details
            </button>
          </div>
          <CompanionPanel key={resolved.device.serial} device={resolved.device} />
          {showCompanionCamera ? (
            <CameraStudioPanel
              serial={cameraSerial}
              deviceName={targetDisplayName}
              autoStartSignal={cameraAutoStartTick}
            />
          ) : (
            companionCamera?.connected && (
              <p className="rounded-xl border border-ink-700 bg-ink-900 px-4 py-3 text-xs text-text-muted">
                Update the Companion on the phone to use its camera.
              </p>
            )
          )}
          <ActivityTabPanel />
        </div>
      ) : (
      <div className="flex flex-1 min-w-0 flex-col overflow-y-auto bg-ink-950 p-5 space-y-4">
        {/* Device Hero Card */}
        <DeviceHeroCard
          activeDevice={activeDevice}
          selectedSerial={activeSerial}
          displayName={targetDisplayName}
          nickname={targetNickname}
          isLive={isLive}
          isWireless={isWireless}
          hasUsb={resolved.hasUsb}
          hasWifi={resolved.hasWifi}
          repairMessage={repairMessage}
          autoReconnecting={
            !isLive &&
            Boolean(
              reconnectingMap[targetRepairKey] ||
                (resolved.saved?.id && reconnectingMap[resolved.saved.id]),
            )
          }
          activeSession={activeSession}
          currentMode={currentMode}
          battery={activeSerial ? batteryMap[activeSerial] : undefined}
          overview={entrySerial ? overviewBySerial[entrySerial] : undefined}
          launching={launching}
          reconnecting={reconnecting}
          refreshing={refreshing}
          onMirror={handlePrimaryLaunch}
          onReconnect={handleReconnect}
          onRefresh={handleRefresh}
          onOpenPair={onOpenPair}
          onViewPhoneDetails={handleViewPhoneDetails}
        />

        {resolved.device?.companion && (
          <CompanionPanel key={resolved.device.companion.deviceId} device={resolved.device} />
        )}

        {/* Section Tabs: Mirroring presets | Activity */}
        <div>
          <div
            className="flex items-center gap-1 border-b border-ink-700"
            role="tablist"
            aria-label="Devices sections"
          >
            <button
              type="button"
              role="tab"
              aria-selected={sectionTab === "presets"}
              onClick={() => setSectionTab("presets")}
              className={`btn-tactile -mb-px flex items-center gap-1.5 border-b-2 px-3 py-2 text-xs font-medium cursor-pointer ${
                sectionTab === "presets"
                  ? "border-gold-400 text-gold-400"
                  : "border-transparent text-text-muted hover:text-text-strong"
              }`}
            >
              <Layers className="h-3.5 w-3.5" />
              <span>Mirroring presets</span>
            </button>

            <button
              type="button"
              role="tab"
              aria-selected={sectionTab === "activity"}
              onClick={() => setSectionTab("activity")}
              className={`btn-tactile -mb-px flex items-center gap-1.5 border-b-2 px-3 py-2 text-xs font-medium cursor-pointer ${
                sectionTab === "activity"
                  ? "border-gold-400 text-gold-400"
                  : "border-transparent text-text-muted hover:text-text-strong"
              }`}
            >
              <History className="h-3.5 w-3.5" />
              <span>Activity</span>
              <span className="rounded border border-ink-700 bg-ink-800 px-1.5 py-0.5 font-mono text-[10px] leading-none text-text">
                {activities.length}
              </span>
              {failedActivityCount > 0 && (
                <span
                  aria-label={`${failedActivityCount} failed`}
                  className="rounded bg-status-danger-bg px-1.5 py-0.5 font-mono text-[10px] leading-none text-status-danger"
                >
                  {failedActivityCount} failed
                </span>
              )}
            </button>
          </div>

          <div role="tabpanel" className="pt-4 space-y-4">
            {sectionTab === "presets" ? (
              <>
                {/* Mode Matrix Grid */}
                <LaunchMatrix currentMode={currentMode} onSelectMode={setCurrentMode} />

        {/* Dynamic Mode-Specific Parameter Dock */}
        {currentMode === "flex" && (
          <div className="space-y-3">
            <div className="flex items-center justify-between">
              <span className="font-mono text-[10px] font-bold uppercase tracking-wider text-text-muted">
                Flex Desktop Tuning
              </span>
              <div className="flex items-center gap-3">
                <button
                  type="button"
                  onClick={() => {
                    if (activeSerial) {
                      resetDeviceDisplay(activeSerial).catch((e) => setError(String(e)));
                    }
                  }}
                  className="btn-tactile text-[10px] font-mono text-text-muted hover:text-status-warning underline cursor-pointer"
                >
                  Reset Density
                </button>
                <button
                  type="button"
                  onClick={handleSetPCResolution}
                  className="btn-tactile text-[10px] font-mono text-text hover:text-text-strong underline cursor-pointer"
                >
                  Match PC Resolution
                </button>
              </div>
            </div>

            <DpiVisualizer dpi={currentDpi} onChange={handleDpiChange} />

            {/* Quick Toggles (write the Flex mode only) */}
            <div className="grid grid-cols-2 gap-3">
              <DeckToggle
                icon={<EyeOff className="h-3.5 w-3.5 text-text-muted" />}
                title="Hide Android taskbar"
                hint="Removes bottom bar for full desktop area."
                checked={flexSettings.hideVirtualTaskbar ?? false}
                onChange={(v) => editMode("flex", { hideVirtualTaskbar: v })}
              />
              <DeckToggle
                icon={<Sun className="h-3.5 w-3.5 text-text-muted" />}
                title="Turn phone screen off"
                hint="Saves battery and protects display."
                checked={flexSettings.turnScreenOff}
                onChange={(v) => editMode("flex", { turnScreenOff: v })}
              />
            </div>
          </div>
        )}

        {currentMode === "mirror" && (
          <div className="space-y-3">
            <span className="font-mono text-[10px] font-bold uppercase tracking-wider text-text-muted">
              Mirror Tuning
            </span>
            <div className="grid grid-cols-2 gap-3">
              <DeckToggle
                icon={<MousePointer2 className="h-3.5 w-3.5 text-text-muted" />}
                title="Show touches"
                hint="Draw visual touch points on screen."
                checked={mirrorSettings.showTouches}
                onChange={(v) => editMode("mirror", { showTouches: v })}
              />
              <DeckToggle
                icon={<Sun className="h-3.5 w-3.5 text-text-muted" />}
                title="Turn phone screen off"
                hint="Darken device during stream."
                checked={mirrorSettings.turnScreenOff}
                onChange={(v) => editMode("mirror", { turnScreenOff: v })}
              />
            </div>
          </div>
        )}

        {currentMode === "camera" && (
          <CameraStudioPanel
            serial={cameraSerial}
            deviceName={targetDisplayName}
            autoStartSignal={cameraAutoStartTick}
          />
        )}

        {currentMode === "hifi" && (
          <div className="rounded-xl border border-ink-700 bg-ink-900 p-4">
            <div className="flex items-center gap-2">
              <Sparkles className="h-4 w-4 text-mist-300" />
              <span className="text-xs font-semibold text-text-strong">
                AV1 / HEVC High-Bitrate Pipeline (20 Mbps · 60 FPS)
              </span>
            </div>
            <p className="mt-1 text-xs text-text leading-relaxed">
              Calibrated for crystal sharp graphics, mobile gaming and typography. Best over 5 GHz Wi-Fi or USB.
            </p>
          </div>
        )}

        {/* Primary Launch Action Bar */}
        {currentMode !== "camera" && (
          <div className="rounded-xl border border-ink-700 bg-ink-900 p-3.5 space-y-3">
            <div className="flex items-center justify-between text-[11px] font-mono text-text-muted">
              <div className="flex items-center gap-2">
                <span className="text-text-muted">TARGET:</span>
                <span className="text-text-strong font-semibold">{activeSerial || "None"}</span>
                <span>·</span>
                <span className="text-text">
                  {currentMode === "flex" ? `FLEX (${currentDpi} DPI)` : currentMode.toUpperCase()}
                </span>
              </div>
              <div className="text-text-muted">CONTAINER: EMBEDDED WINDOW</div>
            </div>

            {activeSession ? (
              <button
                type="button"
                disabled={launching}
                onClick={handlePrimaryLaunch}
                className="btn-tactile w-full flex items-center justify-center gap-2 rounded-lg bg-status-danger-solid py-3 text-xs font-semibold text-text-strong hover:opacity-90 cursor-pointer"
              >
                <Square className="h-3.5 w-3.5 fill-current" />
                <span>Stop Active Stream</span>
              </button>
            ) : (
              <button
                type="button"
                disabled={launching || !activeSerial}
                onClick={handlePrimaryLaunch}
                className="btn-tactile w-full flex items-center justify-center gap-2 rounded-lg bg-gold-400 py-3 text-xs font-semibold text-ink-950 hover:bg-gold-600 cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed"
              >
                <Play className="h-3.5 w-3.5 fill-current" />
                <span>
                  {`Launch ${currentMode === "flex" ? "Desktop Flex" : currentMode === "mirror" ? "Phone Mirror" : "High Fidelity"}`}
                </span>
              </button>
            )}
          </div>
        )}
              </>
            ) : (
              <ActivityTabPanel />
            )}
          </div>
        </div>
      </div>
      )}
    </div>
  );
}
