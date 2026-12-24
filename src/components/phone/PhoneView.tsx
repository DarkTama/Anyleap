import { reportDeviceError } from "@/lib/deviceHealth";
import { useEffect, useRef, useState } from "react";
import {
  AppWindow,
  Bell,
  FolderOpen,
  Images,
  LayoutDashboard,
  MessageSquare,
  Smartphone,
  UploadCloud,
  Usb,
  Wallet,
  Wifi,
  WifiOff,
  X,
} from "lucide-react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { pushToDevice } from "@/lib/tauri";
import { useAppStore } from "@/store/useAppStore";
import { isCompanionSerial, isWifiSerial } from "@/lib/deviceStatus";
import { selectClass, optionClass } from "@/lib/styles";
import {
  onPhoneAudioState,
  onPhoneMessagesUpdated,
  onPhoneOverview,
  phoneGetConversations,
  phoneGetOverview,
  phoneGetSavedNotificationDevices,
  phoneHubUnwatch,
  phoneHubWatch,
} from "@/services/phoneHubService";
import {
  getTotalUnreadMessages,
  usePhoneHubStore,
} from "@/stores/phoneHubStore";
import { logActivity } from "@/stores/activityStore";
import { routeDrop } from "@/lib/companionSend";
import { CompanionTransfers, useCompanionSend } from "./CompanionTransfers";
import type { PhoneHubNotification } from "@/types/phone";
import { OverviewView } from "./OverviewView";
import { MessagesView } from "./MessagesView";
import { IconSerial } from "./useAppIcon";
import { NotificationsView } from "./NotificationsView";
import { MoneyView } from "./MoneyView";
import { GalleryView } from "./GalleryView";
import { FilesView } from "./FilesView";
import { AppsView } from "./AppsView";
import { countActiveMoneyApps } from "@/lib/moneySummary";

export type PhoneSubTab =
  | "overview"
  | "messages"
  | "notifications"
  | "money"
  | "gallery"
  | "files"
  | "apps";

interface PhoneViewProps {
  subTab: PhoneSubTab;
  onSubTabChange: (tab: PhoneSubTab) => void;
  selectedSerial: string | null;
  onSelectSerial: (serial: string) => void;
  notifications: PhoneHubNotification[];
  notificationsLoading: boolean;
  notificationsError: string | null;
  onRefreshNotifications: () => void;
  onOpenSettings?: () => void;
  onOpenPair?: () => void;
}

const NAV_ITEMS: Array<{
  id: PhoneSubTab;
  label: string;
  Icon: typeof LayoutDashboard;
}> = [
  { id: "overview", label: "Overview", Icon: LayoutDashboard },
  { id: "messages", label: "Messages", Icon: MessageSquare },
  { id: "notifications", label: "Notifications", Icon: Bell },
  { id: "money", label: "Money", Icon: Wallet },
  { id: "gallery", label: "Gallery", Icon: Images },
  { id: "files", label: "Files", Icon: FolderOpen },
  { id: "apps", label: "Apps", Icon: AppWindow },
];

const SECTION_TITLES: Record<PhoneSubTab, string> = {
  overview: "Overview",
  messages: "Messages",
  notifications: "Notifications",
  money: "Money",
  gallery: "Gallery",
  files: "Files",
  apps: "Apps",
};

function formatUpdatedAgo(updatedAtMs: number | undefined, nowMs: number): string {
  if (!updatedAtMs) return "Waiting for phone data…";
  const secs = Math.max(0, Math.floor((nowMs - updatedAtMs) / 1000));
  if (secs < 2) return "Updated just now";
  if (secs < 60) return `Updated ${secs} s ago`;
  const mins = Math.floor(secs / 60);
  return `Updated ${mins} m ago`;
}

export function PhoneView({
  subTab: requestedTab,
  onSubTabChange,
  selectedSerial,
  onSelectSerial,
  notifications,
  notificationsLoading,
  notificationsError,
  onRefreshNotifications,
  onOpenSettings,
  onOpenPair,
}: PhoneViewProps) {
  const devices = useAppStore((s) => s.devices);
  const savedDevices = useAppStore((s) => s.savedDevices);
  const nicknames = useAppStore((s) => s.nicknames);
  const notificationStorage = useAppStore((s) => s.notificationStorage);
  // "companion": reached over the phone link while adb is not (SPEC-35).
  const onlineDevices = devices.filter((d) => d.state === "device" || d.state === "companion");

  const [savedHistorySerials, setSavedHistorySerials] = useState<string[]>([]);

  useEffect(() => {
    if (!notificationStorage.historyEnabled || onlineDevices.length > 0) return;
    let cancelled = false;
    void phoneGetSavedNotificationDevices()
      .then((serials) => {
        if (!cancelled && Array.isArray(serials)) {
          setSavedHistorySerials(serials);
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [notificationStorage.historyEnabled, onlineDevices.length]);

  const activeDevice =
    (selectedSerial && onlineDevices.find((d) => d.serial === selectedSerial)) ||
    onlineDevices[0] ||
    null;

  const offlineDevices = (() => {
    if (onlineDevices.length > 0 || !notificationStorage.historyEnabled) return [];
    const seen = new Set<string>();
    const list: Array<{ id: string; label: string }> = [];
    for (const d of savedDevices) {
      const hw = d.hw_serial || d.id;
      if (!hw || seen.has(hw)) continue;
      seen.add(hw);
      list.push({
        id: hw,
        label: nicknames[hw] || nicknames[d.id] || d.label || hw,
      });
    }
    for (const hw of savedHistorySerials) {
      if (!hw || seen.has(hw)) continue;
      seen.add(hw);
      list.push({
        id: hw,
        label: nicknames[hw] || hw,
      });
    }
    return list;
  })();

  const activeOfflineDevice =
    !activeDevice && offlineDevices.length > 0
      ? (selectedSerial && offlineDevices.find((d) => d.id === selectedSerial)) ||
        offlineDevices[0]
      : null;

  const isOffline = !activeDevice && Boolean(activeOfflineDevice);
  const activeSerial = activeDevice?.serial ?? activeOfflineDevice?.id ?? null;
  const activeHwSerial = activeDevice
    ? activeDevice.hw_serial ||
      savedDevices.find(
        (d) => d.lastSerial === activeDevice.serial || d.id === activeDevice.serial,
      )?.hw_serial ||
      activeDevice.serial
    : activeOfflineDevice?.id ?? null;

  const isWireless = activeDevice
    ? Boolean(activeDevice.transports?.wifi && !activeDevice.transports?.usb) ||
      isWifiSerial(activeDevice.serial)
    : false;

  // Without adb the Companion provides everything but Files; a phone once seen over adb
  // also keeps its money history.
  const noAdb = Boolean(activeDevice && isCompanionSerial(activeDevice.serial));
  const navItems = noAdb
    ? NAV_ITEMS.filter(
        ({ id }) =>
          id === "overview" ||
          id === "messages" ||
          id === "notifications" ||
          id === "gallery" ||
          id === "apps" ||
          (Boolean(activeDevice?.hw_serial) && id === "money"),
      )
    : NAV_ITEMS;
  const subTab = navItems.some(({ id }) => id === requestedTab) ? requestedTab : "overview";

  const overview = usePhoneHubStore((s) =>
    activeSerial ? s.overviewsBySerial[activeSerial] : undefined,
  );
  const isStale = usePhoneHubStore((s) =>
    activeSerial ? Boolean(s.staleBySerial[activeSerial]) : false,
  );
  const conversations = usePhoneHubStore((s) =>
    activeSerial ? s.conversationsBySerial[activeSerial] : undefined,
  );
  const mutedPackages = usePhoneHubStore((s) => s.mutedPackages);
  const applyOverview = usePhoneHubStore((s) => s.applyOverview);
  const applyAudioState = usePhoneHubStore((s) => s.applyAudioState);
  const applyConversations = usePhoneHubStore((s) => s.applyConversations);

  const unreadMessages = getTotalUnreadMessages(conversations);

  const [galleryAlbumLabel, setGalleryAlbumLabel] = useState("All albums");
  const [nowMs, setNowMs] = useState(() => Date.now());
  const phoneUploadDir = useAppStore((s) => s.transferFolders.phoneUploadDir);
  const [filesCurrentPath, setFilesCurrentPath] = useState("/storage/emulated/0");
  const [filesReloadKey, setFilesReloadKey] = useState(0);
  const [dragOver, setDragOver] = useState(false);
  const [dropUploading, setDropUploading] = useState<string | null>(null);
  const [dropToast, setDropToast] = useState<{
    text: string;
    tone: "success" | "error";
  } | null>(null);
  const dropToastTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const dropDestination = subTab === "files" ? filesCurrentPath : phoneUploadDir;
  // Files to the phone over the Companion, when it is connected and new enough.
  const companionSend = useCompanionSend(
    isOffline ? null : activeSerial,
    activeDevice?.companion?.deviceId ?? null,
  );
  const sendRef = useRef(companionSend.send);
  sendRef.current = companionSend.send;
  const dropTargetRef = useRef<{
    serial: string | null;
    destDir: string;
    isFilesTab: boolean;
    canSend: boolean;
  }>({
    serial: noAdb ? null : activeSerial,
    destDir: dropDestination,
    isFilesTab: subTab === "files",
    canSend: companionSend.canSend,
  });
  dropTargetRef.current = {
    serial: noAdb || isOffline ? null : activeSerial,
    destDir: dropDestination,
    isFilesTab: subTab === "files",
    canSend: companionSend.canSend,
  };
  const dropRoad = routeDrop({
    isFilesTab: subTab === "files",
    canSend: companionSend.canSend,
    adbSerial: noAdb || isOffline ? null : activeSerial,
  });

  useEffect(() => {
    setFilesCurrentPath("/storage/emulated/0");
  }, [activeSerial]);

  // Single OS drag-and-drop listener for the entire Phone tab so drops work on
  // Overview, Gallery, etc. (phoneUploadDir) and Files (currentPath) without double uploads.
  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;

    const showToast = (text: string, tone: "success" | "error") => {
      setDropToast({ text, tone });
      if (dropToastTimerRef.current) clearTimeout(dropToastTimerRef.current);
      dropToastTimerRef.current = setTimeout(() => setDropToast(null), 4500);
    };

    try {
      void getCurrentWebview()
        .onDragDropEvent((event) => {
          if (cancelled) return;
          const target = dropTargetRef.current;
          const road = routeDrop({
            isFilesTab: target.isFilesTab,
            canSend: target.canSend,
            adbSerial: target.serial,
          });
          if (road === "none") {
            setDragOver(false);
            return;
          }
          if (event.payload.type === "enter" || event.payload.type === "over") {
            setDragOver(true);
          } else if (event.payload.type === "leave") {
            setDragOver(false);
          } else if (event.payload.type === "drop") {
            setDragOver(false);
            const paths = event.payload.paths;
            if (!paths || paths.length === 0) return;
            if (road === "companion") {
              void sendRef.current(paths);
              return;
            }
            const { serial, destDir, isFilesTab } = target;
            if (!serial) return;
            setDropUploading(`Uploading ${paths.length} item(s) to ${destDir}…`);
            void pushToDevice(serial, paths, destDir)
              .then(() => {
                if (cancelled) return;
                logActivity({
                  kind: "files",
                  title: `Sent ${paths.length} file(s) to phone`,
                  detail: `${serial} → ${destDir}`,
                });
                showToast(`Uploaded ${paths.length} item(s) to ${destDir}`, "success");
                if (isFilesTab) {
                  setFilesReloadKey((k) => k + 1);
                }
              })
              .catch((e) => {
                if (cancelled) return;
                showToast(`Upload failed: ${String(e)}`, "error");
              })
              .finally(() => {
                if (!cancelled) setDropUploading(null);
              });
          }
        })
        .then((fn) => {
          if (cancelled) {
            fn();
          } else {
            unlisten = fn;
          }
        })
        .catch(() => {});
    } catch {
      // non-Tauri test environment
    }

    return () => {
      cancelled = true;
      if (dropToastTimerRef.current) clearTimeout(dropToastTimerRef.current);
      if (unlisten) unlisten();
    };
  }, []);

  // Tick every 5s to keep "Updated X s ago" fresh on Overview
  useEffect(() => {
    if (subTab !== "overview") return;
    setNowMs(Date.now());
    const id = setInterval(() => setNowMs(Date.now()), 5000);
    return () => clearInterval(id);
  }, [subTab]);

  // Watch/unwatch backend phone hub + hydrate initial overview & conversations
  useEffect(() => {
    if (!activeSerial || isOffline) return;
    let cancelled = false;

    void phoneHubWatch(activeSerial, ["overview", "notifications"]).catch(() => {});
    phoneGetOverview(activeSerial, true)
      .catch(async (firstErr) => {
        // Dropped wireless transport: reconnect via mDNS, then retry once.
        if (!(await reportDeviceError(firstErr, activeSerial))) throw firstErr;
        return phoneGetOverview(activeSerial, true);
      })
      .then((ov) => {
        if (!cancelled) applyOverview(activeSerial, ov);
      })
      .catch(() => {});
    phoneGetConversations(activeSerial)
      .then((convs) => {
        if (!cancelled) applyConversations(activeSerial, convs);
      })
      .catch(() => {});

    return () => {
      cancelled = true;
      void phoneHubUnwatch(activeSerial).catch(() => {});
    };
  }, [activeSerial, isOffline, applyOverview, applyConversations]);

  // Subscribe to phone hub events while PhoneView is mounted
  useEffect(() => {
    const unlisteners = [
      onPhoneOverview((payload) => {
        applyOverview(payload.serial, payload.overview);
      }),
      onPhoneAudioState((payload) => {
        applyAudioState(payload.serial, payload.playing);
      }),
      onPhoneMessagesUpdated((payload) => {
        phoneGetConversations(payload.serial)
          .then((convs) => applyConversations(payload.serial, convs))
          .catch(() => {});
      }),
    ];
    return () => {
      unlisteners.forEach((p) => p.then((un) => un()).catch(() => {}));
    };
  }, [applyOverview, applyAudioState, applyConversations]);

  if (!activeSerial || (!activeDevice && !activeOfflineDevice)) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center bg-ink-950 p-8 text-center">
        <Smartphone className="mb-3 h-10 w-10 text-ink-700" />
        <p className="text-sm font-medium text-text-strong">No phone connected</p>
        <p className="mt-1 text-xs text-text-muted">
          Connect an Android device via USB or wireless ADB to view overview, messages, notifications, gallery, files, and apps.
        </p>
      </div>
    );
  }

  let subtitle = "";
  if (isOffline && subTab === "notifications") {
    subtitle = "Offline — showing saved history";
  } else if (isOffline && subTab === "money") {
    subtitle = "Offline — showing saved history";
  } else if (isOffline) {
    subtitle = "Offline — connect phone for live data";
  } else if (subTab === "overview") {
    subtitle = isStale
      ? "Stale — phone disconnected"
      : formatUpdatedAgo(overview?.updatedAtMs, nowMs);
  } else if (subTab === "messages") {
    subtitle = "Built from chat notifications · memory only";
  } else if (subTab === "notifications") {
    const notifCount = notifications.length;
    const mutedCount = mutedPackages.length;
    subtitle = `${notifCount} ${notifCount === 1 ? "notification" : "notifications"} · ${mutedCount} ${mutedCount === 1 ? "app" : "apps"} muted`;
  } else if (subTab === "money") {
    const activeApps = countActiveMoneyApps(notificationStorage);
    subtitle = `Estimate from banking and wallet notifications · ${activeApps} ${activeApps === 1 ? "app" : "apps"}`;
  } else if (subTab === "gallery") {
    subtitle = galleryAlbumLabel;
  } else if (subTab === "files") {
    subtitle = "Internal storage";
  } else if (subTab === "apps") {
    subtitle = "Cached per device";
  }

  return (
    <div className="relative flex flex-1 overflow-hidden bg-ink-950">
      {/* Labelled vertical sidebar */}
      <nav
        aria-label="Phone sections"
        className="flex w-[208px] shrink-0 flex-col gap-0.5 border-r border-ink-700 bg-ink-900 px-2 py-3"
      >
        <div className="px-2.5 pt-1 pb-2 font-mono text-[10px] font-bold uppercase tracking-wider text-text-muted">
          Phone
        </div>
        {navItems.map(({ id, label, Icon }) => {
          const isCurrent = subTab === id;
          return (
            <button
              key={id}
              type="button"
              aria-current={isCurrent ? "page" : undefined}
              onClick={() => onSubTabChange(id)}
              className={`btn-tactile flex items-center gap-2.5 rounded-lg border px-2.5 py-2 text-left text-xs font-medium cursor-pointer ${
                isCurrent
                  ? "border-ink-700 bg-ink-800 text-gold-400"
                  : "border-transparent text-text hover:bg-ink-800 hover:text-text-strong"
              }`}
            >
              <Icon className="h-3.5 w-3.5 shrink-0" />
              <span className="min-w-0 flex-1 truncate">{label}</span>
              {id === "messages" && unreadMessages > 0 && (
                <span
                  aria-label={`${unreadMessages} unread`}
                  className="inline-flex min-w-[18px] items-center justify-center rounded-full bg-gold-400 px-1.5 py-0.5 font-mono text-[10px] font-bold leading-none text-ink-950"
                >
                  {unreadMessages}
                </span>
              )}
            </button>
          );
        })}
      </nav>

      {/* Main content area */}
      <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
        <header className="flex min-h-[52px] shrink-0 items-center justify-between gap-3 border-b border-ink-700 bg-ink-900 px-4 py-2">
          <div className="min-w-0">
            <h1 className="text-sm font-semibold leading-5 text-text-strong">
              {SECTION_TITLES[subTab]}
            </h1>
            <div className="truncate text-[11px] text-text-muted">{subtitle}</div>
          </div>

          <div className="flex shrink-0 items-center gap-2">
            <label htmlFor="phone-device-select" className="text-[11px] text-text-muted">
              Device
            </label>
            <select
              id="phone-device-select"
              className={`${selectClass} !w-auto min-w-[160px] !py-1 text-xs`}
              value={activeSerial}
              onChange={(e) => onSelectSerial(e.target.value)}
            >
              {isOffline
                ? offlineDevices.map((d) => (
                    <option key={d.id} value={d.id} className={optionClass}>
                      {d.label}
                    </option>
                  ))
                : onlineDevices.map((d) => (
                    <option key={d.serial} value={d.serial} className={optionClass}>
                      {nicknames[d.serial] || d.companion?.name || d.model || d.serial}
                    </option>
                  ))}
            </select>
            {companionSend.canSend && (
              <button
                type="button"
                onClick={() =>
                  void openDialog({ multiple: true, directory: false })
                    .then((picked) => {
                      const paths = Array.isArray(picked) ? picked : picked ? [picked] : [];
                      return companionSend.send(paths);
                    })
                    .catch(() => {})
                }
                className="btn-tactile rounded-md border border-gold-400 px-2.5 py-1 text-[11px] font-medium text-gold-400 hover:bg-ink-800 cursor-pointer"
              >
                Send files
              </button>
            )}
            <span className="inline-flex items-center gap-1.5 rounded-md border border-ink-700 bg-ink-800 px-2 py-1 font-mono text-[11px] leading-[14px] text-text">
              {isOffline ? (
                <>
                  <WifiOff className="h-3.5 w-3.5 text-text-muted" />
                  Offline
                </>
              ) : noAdb ? (
                <>
                  <Smartphone className="h-3.5 w-3.5 text-mist-300" />
                  Companion
                </>
              ) : isWireless ? (
                <>
                  <Wifi className="h-3.5 w-3.5 text-mist-300" />
                  Wireless
                </>
              ) : (
                <>
                  <Usb className="h-3.5 w-3.5 text-mist-300" />
                  USB
                </>
              )}
            </span>
          </div>
        </header>

        <CompanionTransfers
          rows={companionSend.rows}
          error={companionSend.error}
          phoneName={activeDevice?.companion?.name ?? activeDevice?.model ?? "the phone"}
          onCancel={companionSend.cancelAll}
          onDismiss={companionSend.dismiss}
        />

        {/* An offline view shows what is saved and asks the phone for nothing. */}
        <IconSerial.Provider value={isOffline ? undefined : activeSerial}>
          <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
            {subTab === "notifications" ? (
              <NotificationsView
                serial={activeSerial}
                hwSerial={activeHwSerial ?? activeSerial}
                isOffline={isOffline}
                noAdb={noAdb}
                notifications={notifications}
                loading={notificationsLoading}
                error={notificationsError}
                onRefresh={onRefreshNotifications}
                onOpenSettings={onOpenSettings}
              />
            ) : subTab === "money" ? (
              <MoneyView
                hwSerial={activeHwSerial ?? activeSerial}
                isOffline={isOffline || noAdb}
                onOpenSettings={onOpenSettings}
              />
            ) : isOffline ? (
              <div className="flex flex-1 flex-col items-center justify-center p-8 text-center">
                <WifiOff className="mb-3 h-10 w-10 text-ink-700" />
                <p className="text-sm font-medium text-text-strong">
                  {SECTION_TITLES[subTab]} requires a live phone connection
                </p>
                <p className="mt-1 max-w-md text-xs text-text-muted">
                  Connect your phone via USB or wireless ADB, or view your saved notification history.
                </p>
                <button
                  type="button"
                  onClick={() => onSubTabChange("notifications")}
                  className="btn-tactile mt-3 rounded-lg border border-ink-700 bg-ink-800 px-3 py-1.5 text-xs font-medium text-gold-400 hover:border-gold-400 cursor-pointer"
                >
                  View saved notifications
                </button>
              </div>
            ) : (
              <>
                {subTab === "overview" && (
                  <OverviewView serial={activeSerial} isWireless={isWireless} onOpenPair={onOpenPair} />
                )}
                {subTab === "messages" && (
                  <MessagesView
                    serial={activeSerial}
                    phoneId={activeDevice?.companion?.deviceId}
                    companion={Boolean(activeDevice?.companion) || noAdb}
                  />
                )}
                {subTab === "gallery" && (
                  <GalleryView
                    serial={activeSerial}
                    onAlbumChange={setGalleryAlbumLabel}
                  />
                )}
                {subTab === "files" && (
                  <FilesView
                    serial={activeSerial}
                    onCurrentPathChange={setFilesCurrentPath}
                    reloadKey={filesReloadKey}
                  />
                )}
                {subTab === "apps" && <AppsView serial={activeSerial} />}
              </>
            )}
          </div>
        </IconSerial.Provider>
      </div>

      {dragOver && (
        <div
          role="status"
          className="pointer-events-none absolute inset-3 z-40 flex flex-col items-center justify-center gap-2 rounded-xl border-2 border-dashed border-gold-400 bg-ink-950/90 p-6 text-center"
        >
          <UploadCloud className="h-10 w-10 text-gold-400" />
          <p className="text-sm font-semibold text-text-strong">
            {dropRoad === "companion" ? "Drop files to send to the phone" : "Drop files to upload to phone"}
          </p>
          <p className="rounded-md border border-ink-700 bg-ink-900 px-2.5 py-1 font-mono text-xs text-gold-400">
            {dropRoad === "companion" ? "They land in the phone's Download folder" : `Destination: ${dropDestination}`}
          </p>
        </div>
      )}

      {(dropUploading || dropToast) && (
        <div
          role={dropToast?.tone === "error" ? "alert" : "status"}
          className={`popover-panel absolute bottom-4 left-1/2 -translate-x-1/2 z-50 flex items-center gap-2 rounded-lg border px-3 py-1.5 text-xs shadow-elevated ${
            dropToast?.tone === "error"
              ? "border-status-danger/40 bg-status-danger-bg text-status-danger"
              : "border-gold-400/50 bg-ink-800 text-gold-400"
          }`}
        >
          <span className="max-w-md truncate">
            {dropUploading ?? dropToast?.text}
          </span>
          {!dropUploading && dropToast && (
            <button
              type="button"
              aria-label="Dismiss upload notification"
              onClick={() => setDropToast(null)}
              className="text-text-muted hover:text-text-strong cursor-pointer"
            >
              <X className="h-3.5 w-3.5" />
            </button>
          )}
        </div>
      )}
    </div>
  );
}
