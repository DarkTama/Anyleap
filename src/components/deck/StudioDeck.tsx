/** The Devices page (SPEC-44): one phone, its two paths and what can start now. */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Smartphone, Wifi } from "lucide-react";
import { CameraStudioPanel } from "@/components/CameraStudioPanel";
import { useAppStore } from "@/store/useAppStore";
import { usePhoneHubStore } from "@/stores/phoneHubStore";
import { logActivity } from "@/stores/activityStore";
import { adbErrorDeduper, surfaceAdbError } from "@/lib/adbError";
import { deviceOffers, phoneIds, phoneName, runningOn, type RunningSession } from "@/lib/deviceOffers";
import {
  disconnectArgs,
  isCompanionSerial,
  isWifiSerial,
  MSG_NEEDS_REPAIR,
  refusedWireless,
  resolveDeviceNickname,
  resolveDeviceTarget,
} from "@/lib/deviceStatus";
import { reconnectSavedDevice, refreshAndReconnectDevices, repairKeyFor, syncDevicesAndMigrate } from "@/lib/deviceSync";
import { forgetSaved } from "@/lib/savedDevices";
import { disconnectDevice, getDeviceDetails, screenCloseWindow } from "@/lib/tauri";
import { phoneAudioStop } from "@/services/phoneHubService";
import { DeviceRack } from "./DeviceRack";
import { launchDisplay, reconnectPhone, stopSession } from "./launch";
import { MissingRow } from "./MissingRow";
import { ModeSettingsPanel } from "./ModeSettingsPanel";
import { Notices } from "./Notices";
import { CompanionCard, DebuggingCard } from "./PathCards";
import { PhoneHeader } from "./PhoneHeader";
import { resolveBatteryChipData } from "./phoneOverviewStore";
import { ReadyCards } from "./ReadyCards";
import { RecentActivity } from "./RecentActivity";
import { BUTTON, CARD, PRIMARY } from "./ui";

interface StudioDeckProps {
  onOpenPair?: () => void;
  onViewPhoneDetails?: (serial: string) => void;
}

export function StudioDeck({ onOpenPair, onViewPhoneDetails }: StudioDeckProps) {
  const devices = useAppStore((s) => s.devices);
  const savedDevices = useAppStore((s) => s.savedDevices);
  const sessions = useAppStore((s) => s.sessions);
  const sessionModes = useAppStore((s) => s.sessionModes);
  const helperWindows = useAppStore((s) => s.helperWindows);
  const nicknames = useAppStore((s) => s.nicknames);
  const selectedSerial = useAppStore((s) => s.selectedSerial);
  const setSelectedSerial = useAppStore((s) => s.setSelectedSerial);
  const openPanel = useAppStore((s) => s.openPanel);
  const openModePanel = useAppStore((s) => s.openModePanel);
  const batteryMap = useAppStore((s) => s.batteryMap);
  const repairNeeded = useAppStore((s) => s.repairNeeded);
  const reconnecting = useAppStore((s) => s.reconnecting);
  const setError = useAppStore((s) => s.setError);
  const setSavedDevices = useAppStore((s) => s.setSavedDevices);
  const openDoctor = useAppStore((s) => s.openDoctor);
  const overviews = usePhoneHubStore((s) => s.overviewsBySerial);
  const audioBySerial = usePhoneHubStore((s) => s.audioPlayingBySerial);
  const applyAudioState = usePhoneHubStore((s) => s.applyAudioState);

  const [busy, setBusy] = useState(false);
  // One camera start for each click in the list.
  const [cameraTick, setCameraTick] = useState(0);
  // What a card just opened is brought into view; what was open before stays where it is.
  const opened = useRef(false);
  const reveal = useCallback((element: HTMLDivElement | null) => {
    // The old panel's ref is cleared before the new one is set: that call opens nothing.
    if (!element) return;
    if (opened.current) element.scrollIntoView?.({ block: "nearest" });
    opened.current = false;
  }, []);

  const resolved = useMemo(
    () => resolveDeviceTarget(selectedSerial, devices, savedDevices),
    [selectedSerial, devices, savedDevices],
  );
  const { device, saved, activeSerial, hwSerial, isLive } = resolved;
  const companion = device?.companion ?? null;
  const adbSerial = isLive ? activeSerial : null;
  // A phone only the Companion reaches is asked by its stand-in serial: a saved phone's
  // adb address leads nowhere then.
  const cameraSerial = device && isCompanionSerial(device.serial) ? device.serial : activeSerial;

  const running = runningOn(
    { device, saved },
    sessions,
    sessionModes,
    Boolean(activeSerial && audioBySerial[activeSerial]),
    helperWindows,
  );
  const offers = deviceOffers({ device, saved, running: running.map((r) => r.kind) });

  const ids = phoneIds(device, saved);
  const heard = [...ids, device?.serial ?? ""]
    .map((id) => overviews[id])
    .filter(Boolean)
    .sort((a, b) => (b.updatedAtMs ?? 0) - (a.updatedAtMs ?? 0));
  const overview = heard[0];

  const details = useAppStore((s) => (adbSerial ? s.deviceDetailsCache[adbSerial] : undefined));
  const setDeviceDetails = useAppStore((s) => s.setDeviceDetails);
  useEffect(() => {
    if (!adbSerial || details) return;
    let cancelled = false;
    getDeviceDetails(adbSerial)
      .then((res) => !cancelled && setDeviceDetails(adbSerial, res))
      // Best-effort: the header does without the Android version.
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [adbSerial, details, setDeviceDetails]);

  const nickname =
    device || saved
      ? resolveDeviceNickname(nicknames, {
          serial: activeSerial ?? undefined,
          device: device ?? undefined,
          saved: saved ?? undefined,
        })
      : undefined;
  const name = nickname || phoneName(device, saved, overview?.model || details?.model);
  const repairKey = repairKeyFor({ device, saved, serial: activeSerial });
  const repairMessage = isLive
    ? null
    : (repairNeeded[repairKey] ??
      (saved ? repairNeeded[saved.id] : undefined) ??
      (refusedWireless(device) ? MSG_NEEDS_REPAIR : null));

  // A refusal over Wi-Fi asks to pair again instead (`repairMessage`).
  const unauthorized = device?.state === "unauthorized" && !refusedWireless(device);

  const run = async (action: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await action();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const rescan = async () => {
    setError(null);
    adbErrorDeduper.reset();
    try {
      await refreshAndReconnectDevices({ silentRepair: true, force: true });
    } catch (e) {
      surfaceAdbError(e, setError);
    }
  };

  const tryNow = () =>
    run(async () => {
      if (!saved) return rescan();
      setError(null);
      await reconnectSavedDevice(saved, { silent: false });
    });

  const stop = (session: RunningSession) =>
    run(async () => {
      if (session.sessionId) {
        await stopSession(session.sessionId, session.kind);
      } else if (session.via === "helper" && companion?.deviceId) {
        await screenCloseWindow(companion.deviceId, session.kind === "flex");
      } else if (activeSerial) {
        await phoneAudioStop(activeSerial);
        applyAudioState(activeSerial, false);
      }
    });

  const addresses = [device?.transports?.usb, device?.transports?.wifi].filter(
    (a): a is string => Boolean(a) && isLive,
  );
  if (addresses.length === 0 && saved?.host) addresses.push(`Last address ${saved.host}:${saved.port}`);
  const wifi = isLive ? (device?.transports?.wifi ?? (activeSerial && isWifiSerial(activeSerial) ? activeSerial : null)) : null;
  const disconnect = wifi ? disconnectArgs(wifi) : null;

  const hasCamera = offers.ready.some((c) => c.id === "camera" && c.state !== "update");
  const settingsMode =
    (openPanel === "mirror" || openPanel === "flex") &&
    // Mirror without `adb` has nothing to set; Flex takes its settings either way.
    offers.ready.some((c) => c.id === openPanel && (!c.link || c.id === "flex"))
      ? openPanel
      : null;

  return (
    <div className="flex h-full w-full overflow-hidden select-none bg-ink-950 max-sm:flex-col">
      <DeviceRack
        selectedSerial={activeSerial}
        onSelectDevice={(serial) => {
          // The click that started a camera was for the phone selected then.
          setCameraTick(0);
          setSelectedSerial(serial);
        }}
        onOpenPair={onOpenPair}
        onLaunchCamera={(serial) => {
          setSelectedSerial(serial);
          openModePanel("camera");
          setCameraTick((t) => t + 1);
        }}
      />

      <main className="min-w-0 flex-1 space-y-4 overflow-y-auto p-4">
        {!device && !saved ? (
          <div className={`${CARD} flex flex-wrap items-center gap-3`}>
            <Smartphone className="h-6 w-6 text-text-muted" aria-hidden="true" />
            <div className="min-w-0 flex-1 basis-56">
              <h2 className="text-sm font-semibold text-text-strong">Connect a phone</h2>
              <p className="text-xs text-text-muted">
                Plug in via USB with debugging enabled, or pair wirelessly over Wi-Fi.
              </p>
            </div>
            <button type="button" className={BUTTON} disabled={busy} onClick={() => void run(rescan)}>
              Rescan devices
            </button>
            {onOpenPair && (
              <button type="button" className={PRIMARY} onClick={onOpenPair}>
                <Wifi className="h-3.5 w-3.5" aria-hidden="true" />
                Pair
              </button>
            )}
          </div>
        ) : (
          // Another phone: nothing open in a card of the last one stays.
          <div key={saved?.id ?? device?.hw_serial ?? device?.serial} className="space-y-4">
            <PhoneHeader
              name={name}
              androidVersion={overview?.androidVersion ?? details?.androidVersion}
              online={offers.openPhone}
              lastSeen={overview?.updatedAtMs}
              battery={resolveBatteryChipData(overview, adbSerial ? batteryMap[adbSerial] : undefined)}
              running={running}
              onStop={(s) => void stop(s)}
              onOpenPhone={
                offers.openPhone && device
                  ? () => {
                      setSelectedSerial(device.serial);
                      onViewPhoneDetails?.(device.serial);
                    }
                  : undefined
              }
            />

            <Notices companion={companion} repairMessage={repairMessage} onOpenPair={onOpenPair} />

            <div className="grid grid-cols-[repeat(auto-fit,minmax(14rem,1fr))] items-start gap-2.5">
              <CompanionCard companion={companion} />
              <DebuggingCard
                offers={offers}
                companion={companion}
                adbSerial={adbSerial}
                unauthorized={unauthorized}
                reconnecting={Boolean(reconnecting[repairKey] || (saved && reconnecting[saved.id]))}
                addresses={addresses}
                deviceId={hwSerial ?? activeSerial ?? undefined}
                onReconnect={
                  resolved.isWireless
                    ? () => reconnectPhone({ serial: activeSerial, saved, hwSerial })
                    : undefined
                }
                onDisconnect={
                  disconnect
                    ? async () => {
                        setError(null);
                        await disconnectDevice(...disconnect);
                        await syncDevicesAndMigrate(undefined, undefined, { force: true });
                        logActivity({
                          kind: "device",
                          title: `Disconnected ${wifi}`,
                          deviceId: hwSerial ?? undefined,
                        });
                      }
                    : undefined
                }
                onForget={saved ? async () => setSavedDevices(await forgetSaved(saved.id)) : undefined}
                onTroubleshoot={() => openDoctor(activeSerial ?? device?.serial ?? null)}
                onRescan={rescan}
              />
            </div>

            {offers.ready.length > 0 && (
              <ReadyCards
                offers={offers}
                running={running}
                adbSerial={activeSerial}
                companionId={companion?.deviceId}
                androidVersion={overview?.androidVersion ?? details?.androidVersion ?? null}
                phoneName={name}
                openPanel={openPanel}
                busy={busy}
                onStart={(mode) =>
                  activeSerial &&
                  void run(() =>
                    launchDisplay(mode, { serial: activeSerial, saved, hwSerial, isLive }),
                  )
                }
                onStop={(s) => void stop(s)}
                onPanel={(panel) => {
                  setCameraTick(0);
                  opened.current = Boolean(panel);
                  openModePanel(panel);
                }}
              />
            )}

            {settingsMode && (
              <div key={settingsMode} ref={reveal}>
                <ModeSettingsPanel mode={settingsMode} adbSerial={adbSerial} />
              </div>
            )}
            {openPanel === "camera" && hasCamera && (
              <div ref={reveal}>
                <CameraStudioPanel
                  serial={cameraSerial}
                  deviceName={name}
                  autoStartSignal={cameraTick}
                  onAutoStartHandled={() => setCameraTick(0)}
                  deviceId={hwSerial ?? cameraSerial ?? undefined}
                />
              </div>
            )}

            <MissingRow
              offers={offers}
              unauthorized={unauthorized}
              adbSerial={adbSerial}
              phoneName={name}
              busy={busy}
              onTryNow={() => void tryNow()}
              onOpenPair={onOpenPair}
            />

            <RecentActivity ids={ids} />
          </div>
        )}
      </main>
    </div>
  );
}
