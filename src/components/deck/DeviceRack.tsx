/** The list on the left (SPEC-44 §5): one row per phone, a chip for each path that works. */
import { useEffect, useState } from "react";
import { Plus } from "lucide-react";
import { useAppStore } from "@/store/useAppStore";
import { usePhoneHubStore } from "@/stores/phoneHubStore";
import { deviceOffers, phoneName, runningOn, type RunningSession } from "@/lib/deviceOffers";
import {
  buildRows,
  getNicknameKey,
  isCompanionSerial,
  isWifiSerial,
  refusedWireless,
  resolveDeviceNickname,
  resolveDeviceTarget,
  savedHardwareKey,
} from "@/lib/deviceStatus";
import { repairKeyFor } from "@/lib/deviceSync";
import { saveNickname } from "@/lib/settingsStore";
import { launchMode } from "@/lib/modeActions";
import type { DeviceInfo, SavedDevice } from "@/lib/types";
import { launchDisplay, reconnectPhone, stopSession } from "./launch";
import { RUNNING_LABEL } from "./PhoneHeader";
import { resolveBatteryChipData } from "./phoneOverviewStore";
import { flexLinkOpen, phoneSoundStart, screenCloseWindow, screenOpen } from "@/lib/tauri";
import { useBatteryPolling } from "./rack/useBatteryPolling";
import { RackHeader } from "./rack/RackHeader";
import { RackEmptyState } from "./rack/RackEmptyState";
import { DeviceListItem } from "./rack/DeviceListItem";
import { PRIMARY } from "./ui";

interface DeviceRackProps {
  selectedSerial: string | null;
  onSelectDevice: (serial: string) => void;
  onOpenPair?: () => void;
  onLaunchCamera?: (serial: string) => void;
}

export function DeviceRack({ selectedSerial, onSelectDevice, onOpenPair, onLaunchCamera }: DeviceRackProps) {
  const devices = useAppStore((s) => s.devices);
  const savedDevices = useAppStore((s) => s.savedDevices);
  const sessions = useAppStore((s) => s.sessions);
  const sessionModes = useAppStore((s) => s.sessionModes);
  const helperWindows = useAppStore((s) => s.helperWindows);
  const currentMode = useAppStore((s) => s.currentMode);
  const setError = useAppStore((s) => s.setError);
  const nicknames = useAppStore((s) => s.nicknames);
  const setNickname = useAppStore((s) => s.setNickname);
  const batteryMap = useAppStore((s) => s.batteryMap);
  const setBatteryInfo = useAppStore((s) => s.setBatteryInfo);
  const repairNeeded = useAppStore((s) => s.repairNeeded);
  const reconnecting = useAppStore((s) => s.reconnecting);
  const overviews = usePhoneHubStore((s) => s.overviewsBySerial);
  const audioBySerial = usePhoneHubStore((s) => s.audioPlayingBySerial);
  const [busy, setBusy] = useState<string | null>(null);

  const { savedRows, otherDevices } = buildRows(devices, savedDevices, sessions);
  const rows: { device: DeviceInfo | null; saved: SavedDevice | null }[] = [
    ...otherDevices.map((device) => ({ device, saved: null })),
    ...savedRows.map((r) => ({ device: r.device ?? null, saved: r.saved })),
  ];

  useBatteryPolling(devices, setBatteryInfo);

  // If no phone is selected yet, pick the first one.
  useEffect(() => {
    if (selectedSerial) return;
    const first = resolveDeviceTarget(null, devices, savedDevices).activeSerial;
    if (first) onSelectDevice(first);
  }, [devices, savedDevices, selectedSerial, onSelectDevice]);

  const run = async (key: string, action: () => Promise<unknown>) => {
    setBusy(key);
    try {
      await action();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(null);
    }
  };

  const rename = async (name: string, device: DeviceInfo | null, saved: SavedDevice | null, serial?: string) => {
    const key = getNicknameKey({ serial, saved: saved ?? undefined, device: device ?? undefined });
    try {
      // The name the phone had under its stand-in serial must not come back.
      const standIn = device?.companion && `companion-${device.companion.deviceId}`;
      if (standIn && standIn !== key && standIn !== serial && nicknames[standIn]) {
        await saveNickname(standIn, "");
        setNickname(standIn, "");
      }
      for (const k of new Set([key, serial].filter((k): k is string => Boolean(k)))) {
        await saveNickname(k, name);
        setNickname(k, name);
      }
    } catch (e) {
      setError(String(e));
    }
  };

  return (
    <aside
      aria-label="Phones"
      className="flex shrink-0 flex-col border-ink-700 bg-ink-900 select-none sm:h-full sm:w-56 sm:border-r max-sm:max-h-52 max-sm:border-b"
    >
      <RackHeader deviceCount={rows.length} />

      <div className="flex-1 space-y-2 overflow-y-auto p-2.5">
        {rows.length === 0 && <RackEmptyState />}

        {rows.map(({ device, saved }) => {
          // The stand-in serial only stands for the phone when nothing else does.
          const adbSerial = device && !(saved && isCompanionSerial(device.serial)) ? device.serial : undefined;
          const serial = adbSerial ?? (saved ? saved.lastSerial || `${saved.host}:${saved.port}` : "");
          const running = runningOn(
            { device, saved },
            sessions,
            sessionModes,
            Boolean(audioBySerial[serial]),
            helperWindows,
          );
          const offers = deviceOffers({ device, saved, running: running.map((r) => r.kind) });
          const nickname = resolveDeviceNickname(nicknames, {
            serial: adbSerial,
            saved: saved ?? undefined,
            device: device ?? undefined,
          });
          const key = saved?.id ?? device?.hw_serial ?? serial;
          const repairKey = repairKeyFor({ device, saved, serial });
          const pairAgain =
            !offers.adb &&
            Boolean(repairNeeded[repairKey] || (saved && repairNeeded[saved.id]) || refusedWireless(device));
          const isSelected = [
            serial,
            saved?.hw_serial,
            device?.hw_serial,
            device?.serial,
            device?.transports?.usb,
            device?.transports?.wifi,
          ].some((id) => Boolean(id) && id === selectedSerial);
          const session =
            running.find((r) => r.sessionId) ?? running.find((r) => r.via === "helper");
          const stopRunning = (s: RunningSession) =>
            run(key, () =>
              s.via === "helper" && device?.companion
                ? screenCloseWindow(device.companion.deviceId, s.kind === "flex")
                : stopSession(s.sessionId!, s.kind),
            );
          const cameraSerial = device && isCompanionSerial(device.serial) ? device.serial : serial;
          const camera =
            currentMode === "camera" && offers.ready.some((c) => c.id === "camera" && c.state === "start");

          const mode = launchMode(currentMode);
          const display =
            currentMode === "camera"
              ? undefined
              : offers.ready.find((c) => c.id === mode && (c.state === "start" || c.state === "connect"));

          const action = session
            ? { label: "Stop", stop: true, run: () => void stopRunning(session) }
            : camera && onLaunchCamera
              ? { label: "Start camera", run: () => onLaunchCamera(cameraSerial) }
              : display?.link
                ? {
                    label: `Start ${RUNNING_LABEL[mode]}`,
                    run: () => {
                      onSelectDevice(serial);
                      const open = mode === "flex" ? flexLinkOpen : screenOpen;
                      void run(key, () =>
                        mode === "flex"
                          ? open(device!.companion!.deviceId)
                          : screenOpen(
                              device!.companion!.deviceId,
                              !useAppStore.getState().modeDefaults.mirror.noAudio,
                            ),
                      );
                    },
                  }
                : display
                ? {
                    label: `Start ${RUNNING_LABEL[mode]}`,
                    run: () => {
                      onSelectDevice(serial);
                      void run(key, () =>
                        launchDisplay(mode, {
                          serial,
                          saved: saved && (!offers.adb || isWifiSerial(serial)) ? saved : null,
                          hwSerial: device?.hw_serial ?? saved?.hw_serial ?? null,
                          isLive: offers.adb,
                        }),
                      );
                    },
                  }
                : offers.ready.some((c) => c.id === "audio" && c.state === "start") && device?.companion
                  ? {
                      label: "Start Audio",
                      run: () => {
                        onSelectDevice(serial);
                        void run(key, () => phoneSoundStart(device.companion!.deviceId));
                      },
                    }
                  : // Nothing to start: an offline saved phone can still be connected.
                  !offers.adb && saved?.host && saved.port
                  ? {
                      label: "Connect",
                      reconnect: true,
                      run: () => {
                        onSelectDevice(serial);
                        void run(key, () =>
                          reconnectPhone({
                            serial,
                            saved,
                            hwSerial: device?.hw_serial ?? saved.hw_serial ?? null,
                          }),
                        );
                      },
                    }
                  : null;

          return (
            <DeviceListItem
              key={key}
              name={nickname || phoneName(device, saved, overviews[device?.serial ?? serial]?.model)}
              realName={nickname ? phoneName(device, saved) : undefined}
              isSelected={isSelected}
              companion={offers.companion === "connected"}
              debugging={offers.adb}
              running={running.map((r) => r.kind)}
              reconnecting={
                !offers.adb &&
                Boolean(saved && (reconnecting[savedHardwareKey(saved)] || reconnecting[saved.id]))
              }
              pairAgain={pairAgain}
              foreignDebugger={Boolean(device?.companion?.connected && device.companion.foreignAdb)}
              battery={
                offers.openPhone && device
                  ? resolveBatteryChipData(overviews[device.serial], batteryMap[device.serial])
                  : null
              }
              action={action}
              busy={busy === key}
              onSelect={() => onSelectDevice(serial)}
              onRename={(name) => void rename(name, device, saved, adbSerial)}
              nickname={nickname ?? ""}
            />
          );
        })}

        {onOpenPair && (
          <button type="button" className={`${PRIMARY} w-full`} onClick={onOpenPair}>
            <Plus className="h-3.5 w-3.5" aria-hidden="true" />
            Add a phone
          </button>
        )}
      </div>
    </aside>
  );
}
