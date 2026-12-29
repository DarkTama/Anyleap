import { useEffect, useMemo, useRef, useState } from "react";
import { StudioDeck } from "@/components/deck/StudioDeck";
import { PhoneView, type PhoneSubTab } from "@/components/phone/PhoneView";
import { ComputersView } from "@/components/computers/ComputersView";
import { SettingsPanel, type SettingsTarget } from "@/components/SettingsPanel";
import type { SettingsFocusTarget } from "@/components/settings/SettingsShell";
import { AppHeader, type ShellTab } from "@/components/shell/AppHeader";
import { CommandPalette } from "@/components/shell/CommandPalette";
import { ConnectionDoctor } from "@/components/ConnectionDoctor";
import { TimelineDrawer } from "@/components/deck/TimelinePanel";
import { PairDialog } from "@/components/PairDialog";
import { useAppStore } from "@/store/useAppStore";
import {
  getDefaultTransferFolders,
  listSessions,
  onHelperWindowsChanged,
  onMirrorNotice,
  onSessionExited,
  onSessionReplaced,
  onSessionRestarting,
  onSessionStarted,
  setTransferFoldersConfig,
  onScreenPower,
  stopMirror,
  saveScreenshot,
  startRecording,
  stopRecording,
  openUrlOnDevice,
  phoneLinkDnd,
  phoneLinkSetDnd,
  setScrollFeel,
  onPhoneLinkReceived,
  onPhoneLinkTransfer,
  hideMainWindow,
  flexLinkOpen,
  screenActiveWindows,
  screenOpen,
  phoneSoundStart,
} from "@/lib/tauri";
import { announceReceived } from "@/lib/companionSend";
import { useCompanionSendStore } from "@/stores/companionSendStore";
import { sessionFor, sessionIdFor } from "@/lib/sessionChoice";
import { MSG_NEEDS_REPAIR, PAIR_WIRELESS_LABEL, phonePath, resolveDeviceNickname, resolveDeviceTarget } from "@/lib/deviceStatus";
import { launchSelected } from "@/components/deck/launch";
import { surfaceAdbError } from "@/lib/adbError";
import { applyPhoneReconnect, refreshAndReconnectDevices } from "@/lib/deviceSync";
import { useCompanionEvents } from "@/lib/companionEvents";
import { usePhoneOverviewListener } from "@/components/deck/phoneOverviewStore";
import { usePhoneAudioListener } from "@/components/phone/useAudioOnly";
import { listSaved } from "@/lib/savedDevices";
import { loadControlConfig } from "@/lib/controlConfig";
import {
  getNicknames,
  loadAppPrefs,
  loadModeDefaults,
  loadNotificationStorage,
  loadTransferFolders,
  runFileSyncMigration,
  saveNotificationStorage,
} from "@/lib/persist";
import {
  isValidAndroidPackage,
  migrateInvalidPerAppEntries,
} from "@/lib/notificationStorage";
import { toScrollConfig, type MirrorMode, type ModeDefaultsV2 } from "@/lib/modeSettings";
import {
  launchMode,
  type OpenPhoneTabPayload,
  type OpenSettingsPayload,
} from "@/lib/modeActions";
import {
  isStaleSessionExit,
  lastWindowedSessionEnded,
} from "@/lib/mirrorWindowPlan";
import {
  onPhoneNotifications,
  phoneGetSavedNotificationPackages,
  phoneRepublishNotifications,
  phoneSetNotificationStorageConfig,
} from "@/services/phoneHubService";
import { usePhoneHubStore } from "@/stores/phoneHubStore";
import { DND_ACCESS_LINE, DND_ASKED_LINE } from "@/components/phone/useCompanionDnd";
import type { PhoneHubNotification } from "@/types/phone";
import { UpdateModal } from "@/components/shell/UpdateModal";
import { useAppUpdateStore } from "@/stores/appUpdateStore";
import { useKvmStore } from "@/stores/kvmStore";
import { kvmPrefsLoaded } from "@/stores/kvmPrefs";
import { kvmOpenUrlOnLinked } from "@/services/kvmService";
import { logActivity, useActivityStore } from "@/stores/activityStore";
import { buildCommands, dndSerial, normalizeOpenableUrl, paletteModes } from "@/lib/commandPalette";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { listen } from "@tauri-apps/api/event";
import { save as saveDialog } from "@tauri-apps/plugin-dialog";
import { invoke } from "@tauri-apps/api/core";
import { revealItemInDir } from "@tauri-apps/plugin-opener";

const EMPTY_NOTIFICATIONS: PhoneHubNotification[] = [];

interface AppToast {
  text: string;
  actionLabel?: string;
  onAction?: () => void;
}


/** Tells Rust what the log calls this phone when its session ends (SPEC-38). */
function sendSessionLabel(serial: string) {
  const { devices, savedDevices, nicknames } = useAppStore.getState();
  const resolved = resolveDeviceTarget(serial, devices, savedDevices);
  const device = resolved.device ?? undefined;
  const saved = resolved.saved ?? undefined;
  const label =
    resolveDeviceNickname(nicknames, { serial, device, saved }) ||
    saved?.label ||
    device?.model ||
    device?.product ||
    serial;
  void invoke("session_label", { serial, label, deviceId: resolved.hwSerial ?? serial })?.catch(() => {});
}

function App() {
  const error = useAppStore((s) => s.error);
  const sessions = useAppStore((s) => s.sessions);
  const setSessions = useAppStore((s) => s.setSessions);
  const upsertSession = useAppStore((s) => s.upsertSession);
  const removeSession = useAppStore((s) => s.removeSession);
  const setSavedDevices = useAppStore((s) => s.setSavedDevices);
  const setControlConfig = useAppStore((s) => s.setControlConfig);
  const setModeDefaults = useAppStore((s) => s.setModeDefaults);
  const setAppPrefs = useAppStore((s) => s.setAppPrefs);
  const setTransferFolders = useAppStore((s) => s.setTransferFolders);
  const setDefaultTransferFolders = useAppStore((s) => s.setDefaultTransferFolders);
  const setNotificationStorage = useAppStore((s) => s.setNotificationStorage);
  const setVaultError = useAppStore((s) => s.setVaultError);
  const setError = useAppStore((s) => s.setError);
  const setNicknames = useAppStore((s) => s.setNicknames);
  const [errorDetails, setErrorDetails] = useState<string | null>(null);
  const [showDetails, setShowDetails] = useState(false);
  const [activeTab, setActiveTab] = useState<ShellTab>("devices");
  const [settingsTarget, setSettingsTarget] = useState<SettingsTarget | null>(null);
  const [phoneSubTab, setPhoneSubTab] = useState<PhoneSubTab>("overview");
  const [settingsFocusTarget, setSettingsFocusTarget] = useState<SettingsFocusTarget | null>(null);
  const [selectedPhoneSerial, setSelectedPhoneSerial] = useState<string | null>(null);
  const prevOnlineSerialsRef = useRef<Set<string>>(new Set());
  const [pairOpen, setPairOpen] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [toast, setToast] = useState<AppToast | null>(null);
  const toastTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const restartingSerialsRef = useRef<Set<string>>(new Set());
  const restartingIdsRef = useRef<Map<string, string>>(new Map());
  const restartingModesRef = useRef<Map<string, MirrorMode>>(new Map());

  const devices = useAppStore((s) => s.devices);
  const savedDevices = useAppStore((s) => s.savedDevices);
  const selectedSerial = useAppStore((s) => s.selectedSerial);
  const openDoctor = useAppStore((s) => s.openDoctor);
  const setTimelineOpen = useAppStore((s) => s.setTimelineOpen);
  const kvmRunning = useKvmStore(
    (s) => s.status.allow_control ?? s.status.is_host_running
  );

  const onlineDevices = devices.filter((d) => phonePath(d) === "adb");
  // SPEC-35: a Companion-only phone has notifications too.
  const phoneDevices = devices.filter((d) => phonePath(d) !== null);
  const activePhoneSerial =
    selectedPhoneSerial && phoneDevices.some((d) => d.serial === selectedPhoneSerial)
      ? selectedPhoneSerial
      : phoneDevices[0]?.serial ?? null;

  const phoneNotifications = usePhoneHubStore((s) =>
    activePhoneSerial
      ? s.notificationsBySerial[activePhoneSerial] ?? EMPTY_NOTIFICATIONS
      : EMPTY_NOTIFICATIONS,
  );
  const applyNotifications = usePhoneHubStore((s) => s.applyNotifications);
  const markSerialDisconnected = usePhoneHubStore((s) => s.markSerialDisconnected);

  // Clear per-serial memory-only state when a phone disconnects
  useEffect(() => {
    const current = new Set(onlineDevices.map((d) => d.serial));
    for (const prevSerial of prevOnlineSerialsRef.current) {
      if (!current.has(prevSerial)) {
        markSerialDisconnected(prevSerial);
      }
    }
    prevOnlineSerialsRef.current = current;
  }, [onlineDevices, markSerialDisconnected]);

  // Load persisted Phone Hub settings
  useEffect(() => {
    void usePhoneHubStore.getState().loadPersistedSettings();
  }, []);

  // What the Companions push. Rust shows the notification for what is new (SPEC-38).
  useEffect(() => {
    const unlistenPromise = onPhoneNotifications(({ serial, items }) => {
      applyNotifications(serial, items);
    });

    return () => {
      unlistenPromise.then((un) => un()).catch(() => {});
    };
  }, [applyNotifications]);

  usePhoneOverviewListener();
  usePhoneAudioListener();

  // SPEC-35: Companion phones repeat their Overview only while a view shows it.
  useCompanionEvents(
    activeTab === "devices" || (activeTab === "phone" && phoneSubTab === "overview"),
  );

  // Event listeners + initial hydrate.
  useEffect(() => {
    const unlisteners = [
      onSessionRestarting((e) => {
        restartingSerialsRef.current.add(e.payload.serial);
        restartingIdsRef.current.set(e.payload.serial, e.payload.id);
        const prevMode = useAppStore.getState().sessionModes[e.payload.id];
        if (prevMode) {
          restartingModesRef.current.set(e.payload.serial, prevMode);
        }
      }),
      onSessionStarted((e) => {
        const savedMode = restartingModesRef.current.get(e.payload.serial);
        upsertSession(e.payload, savedMode);
        restartingSerialsRef.current.delete(e.payload.serial);
        restartingIdsRef.current.delete(e.payload.serial);
        restartingModesRef.current.delete(e.payload.serial);
        sendSessionLabel(e.payload.serial);
        if (e.payload.mode !== "camera") {
          const st = useAppStore.getState();
          const sessionMode = st.sessionModes[e.payload.id] ?? savedMode ?? launchMode(st.currentMode);
          const modeKey = sessionMode === "camera" ? "mirror" : sessionMode;
          const scroll = st.modeDefaults[modeKey].scroll;
          void setScrollFeel(e.payload.serial, toScrollConfig(scroll)).catch(() => {});
          st.setDeviceToggle(e.payload.serial, "swipeScroll", scroll.style === "paged");
          if (typeof e.payload.turn_screen_off === "boolean") {
            st.setDeviceToggle(e.payload.serial, "screenOff", e.payload.turn_screen_off);
          }
        }
      }),
      onSessionReplaced((e) => removeSession(e.payload)),
      // SPEC-29: the detector turned the phone screen on/off; the toggle follows.
      onScreenPower((e) => useAppStore.getState().setDeviceToggle(e.payload.serial, "screenOff", e.payload.off)),
      onSessionExited((e) => {
        const state = useAppStore.getState();
        const endedSession = state.sessions.find((x) => x.id === e.payload.id);
        removeSession(e.payload.id);
        const targetSerial = e.payload.serial || endedSession?.serial || "";
        const staleExit = isStaleSessionExit({
          exitedId: e.payload.id,
          exitedSerial: targetSerial,
          activeSessions: useAppStore.getState().sessions,
          restartingSessionIdForSerial: targetSerial
            ? restartingIdsRef.current.get(targetSerial)
            : undefined,
        });
        if (staleExit) {
          return;
        }
        if (targetSerial) {
          restartingSerialsRef.current.delete(targetSerial);
          restartingIdsRef.current.delete(targetSerial);
          restartingModesRef.current.delete(targetSerial);
        }
        if (targetSerial) {
          if (
            lastWindowedSessionEnded({
              exitedSerial: targetSerial,
              activeSessions: useAppStore.getState().sessions,
              restartingSerials: restartingSerialsRef.current,
            })
          ) {
            useAppStore.getState().setDeviceToggle(targetSerial, "swipeScroll", false);
            useAppStore.getState().setDeviceToggle(targetSerial, "screenOff", false);
          }
        }
        if (e.payload.last_error) {
          setError(e.payload.last_error);
          setErrorDetails(e.payload.stderr || null);
          setShowDetails(false);
        }
      }),
      listen<{ reason?: string; proc?: string }>("kvm-leap-blocked", () => {
        const kvmState = useKvmStore.getState();
        const linkedName =
          kvmState.status.linked_peer?.name ||
          kvmState.topology.computers.find((c) => !c.is_local)?.name ||
          "Linked PC";
        const msg = `Can't move to ${linkedName} while an administrator window is focused`;
        setToast({ text: msg });
        if (toastTimerRef.current) clearTimeout(toastTimerRef.current);
        toastTimerRef.current = setTimeout(() => setToast(null), 4000);
      }),
      listen<ModeDefaultsV2>("mode-defaults", (e) => {
        if (e.payload) useAppStore.getState().setModeDefaults(e.payload);
      }),
      listen<OpenSettingsPayload>("open-settings", (e) => {
        if (!e.payload) return;
        setActiveTab("settings");
        setSettingsTarget((prev) => ({
          section: e.payload.section,
          mode: e.payload.mode,
          tick: (prev?.tick ?? 0) + 1,
        }));
      }),
      listen<OpenPhoneTabPayload>("open-phone-tab", (e) => {
        if (!e.payload) return;
        setSelectedPhoneSerial(e.payload.serial);
        setPhoneSubTab(e.payload.tab);
        setActiveTab("phone");
      }),
      onMirrorNotice((e) => {
        setToast({ text: e.payload.text });
        if (toastTimerRef.current) clearTimeout(toastTimerRef.current);
        toastTimerRef.current = setTimeout(() => setToast(null), 6000);
      }),
      onPhoneLinkReceived((e) => {
        announceReceived(e, {
          toast: (text, open) => {
            setToast({
              text,
              ...(open
                ? {
                    actionLabel: "Open folder",
                    onAction: () => {
                      void revealItemInDir(open).catch((err) => setError(String(err)));
                    },
                  }
                : {}),
            });
            if (toastTimerRef.current) clearTimeout(toastTimerRef.current);
            toastTimerRef.current = setTimeout(() => setToast(null), 8000);
          },
        });
      }),
      onPhoneLinkTransfer((e) => useCompanionSendStore.getState().apply(e)),
      onHelperWindowsChanged((windows) => useAppStore.getState().setHelperWindows(windows)),
      // SPEC-38: Rust reconnects dropped wireless phones; this shows it and saves a new address.
      listen<Parameters<typeof applyPhoneReconnect>[0]>("phone-reconnect", (e) => {
        void applyPhoneReconnect(e.payload).catch(() => {});
      }),
    ];
    const onWindowOpenSettings = (ev: Event) => {
      const detail = (ev as CustomEvent<OpenSettingsPayload>).detail;
      if (!detail) return;
      setActiveTab("settings");
      setSettingsTarget((prev) => ({
        section: detail.section,
        mode: detail.mode,
        tick: (prev?.tick ?? 0) + 1,
      }));
    };
    const onWindowOpenPhoneTab = (ev: Event) => {
      const detail = (ev as CustomEvent<OpenPhoneTabPayload>).detail;
      if (!detail) return;
      setSelectedPhoneSerial(detail.serial);
      setPhoneSubTab(detail.tab);
      setActiveTab("phone");
    };
    window.addEventListener("anyleap:open-settings", onWindowOpenSettings);
    window.addEventListener("anyleap:open-phone-tab", onWindowOpenPhoneTab);
    screenActiveWindows()
      .then((windows) => useAppStore.getState().setHelperWindows(windows))
      .catch(() => {});
    listSessions()
      .then((list) => {
        setSessions(list);
        for (const s of list) {
          if (s.mode !== "camera" && typeof s.turn_screen_off === "boolean") {
            useAppStore.getState().setDeviceToggle(s.serial, "screenOff", s.turn_screen_off);
          }
        }
      })
      .catch(() => {});
    return () => {
      if (toastTimerRef.current) clearTimeout(toastTimerRef.current);
      window.removeEventListener("anyleap:open-settings", onWindowOpenSettings);
      window.removeEventListener("anyleap:open-phone-tab", onWindowOpenPhoneTab);
      unlisteners.forEach((p) => p.then((un) => un()));
    };
  }, [setSessions, upsertSession, removeSession, setError]);

  // Load saved devices, migrate legacy IP:port entries, and auto-reconnect wireless phones.
  useEffect(() => {
    let cancelled = false;
    (async () => {
      const saved = await listSaved().catch(() => []);
      if (cancelled) return;
      setSavedDevices(saved);
      await refreshAndReconnectDevices({ silentRepair: true }).catch((e) => {
        if (!cancelled) surfaceAdbError(e, setError);
      });
    })();
    return () => {
      cancelled = true;
    };
  }, [setSavedDevices, setError]);

  // Load the persisted control-bar config on launch.
  useEffect(() => {
    loadControlConfig().then(setControlConfig).catch(() => {});
  }, [setControlConfig]);

  // Load persisted quality settings + app prefs on launch; run the update check.
  useEffect(() => {
    loadModeDefaults()
      .then((m) => {
        setModeDefaults(m.modeDefaults, m.notice);
        const st = useAppStore.getState();
        for (const s of st.sessions) {
          if (s.mode === "camera") continue;
          const sessionMode = st.sessionModes[s.id] ?? launchMode(st.currentMode);
          const modeKey = sessionMode === "camera" ? "mirror" : sessionMode;
          const scroll = m.modeDefaults[modeKey].scroll;
          void setScrollFeel(s.serial, toScrollConfig(scroll)).catch(() => {});
          st.setDeviceToggle(s.serial, "swipeScroll", scroll.style === "paged");
        }
      })
      .catch(() => {});
    loadAppPrefs()
      .then((p) => {
        setAppPrefs(p);
        if (p.checkUpdates) void useAppUpdateStore.getState().checkForUpdates();
      })
      .catch(() => {});
    getDefaultTransferFolders()
      .then(setDefaultTransferFolders)
      .catch(() => {});
    loadTransferFolders()
      .then((tf) => {
        setTransferFolders(tf);
        void setTransferFoldersConfig(tf.receiveDir, tf.phoneUploadDir).catch(() => {});
      })
      .catch(() => {});
    Promise.all([
      loadNotificationStorage(),
      phoneGetSavedNotificationPackages().catch(() => null),
    ])
      .then(([ns, savedPkgs]) => {
        let nextNs = ns;
        if (Array.isArray(savedPkgs)) {
          const savedSet = new Set(savedPkgs);
          const migrated = migrateInvalidPerAppEntries(ns, savedSet);
          if (migrated.dropped.length > 0) {
            nextNs = migrated.settings;
            void saveNotificationStorage(nextNs).catch(() => {});
            const hub = usePhoneHubStore.getState();
            for (const droppedPkg of migrated.dropped) {
              if (hub.sensitivePackages.includes(droppedPkg)) {
                hub.setPackageSensitive(droppedPkg, false);
              }
            }
          }
          const hub = usePhoneHubStore.getState();
          for (const sensPkg of hub.sensitivePackages) {
            if (!isValidAndroidPackage(sensPkg) && !savedSet.has(sensPkg)) {
              hub.setPackageSensitive(sensPkg, false);
            }
          }
        }
        setNotificationStorage(nextNs);
        return phoneSetNotificationStorageConfig(nextNs);
      })
      .then((status) => {
        setVaultError(status.vaultError ?? null);
      })
      .catch((err) => {
        const msg = String(err);
        if (msg.includes("VAULT_DECRYPT_FAILED")) {
          setVaultError(msg);
        }
      });
    getNicknames().then(setNicknames).catch(() => {});
    void useActivityStore.getState().load();
    void useKvmStore
      .getState()
      .init()
      .then(() => {
        // SPEC-28 §5.4 step 6: keep file copy-paste off for users who had the retired gate
        // off. Without the settings it would only mark itself done.
        if (!kvmPrefsLoaded()) return;
        return runFileSyncMigration({
          get: () => useKvmStore.getState().settings,
          update: (patch) => useKvmStore.getState().updateSettings(patch),
        });
      })
      .catch(() => {});
  }, [setModeDefaults, setAppPrefs, setTransferFolders, setDefaultTransferFolders, setNotificationStorage, setVaultError, setNicknames]);

  // Global Ctrl+K shortcut for Command Palette
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        const el = document.activeElement as HTMLElement | null;
        const tag = el?.tagName?.toLowerCase();
        if (tag === "input" || tag === "textarea" || tag === "select" || el?.isContentEditable) {
          return;
        }
        e.preventDefault();
        setPaletteOpen((v) => !v);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  // Minimize to tray on close when enabled (read live pref to avoid a stale closure).
  useEffect(() => {
    const unlisten = getCurrentWindow().onCloseRequested((e) => {
      if (useAppStore.getState().appPrefs.minimizeToTrayOnClose) {
        e.preventDefault();
        void hideMainWindow();
      }
    });
    return () => {
      unlisten.then((un) => un());
    };
  }, []);

  const kvmHasPeers = useKvmStore((s) => s.status.connected_peers.length > 0 || s.topology.computers.length > 1);

  const paletteCommands = useMemo(() => {
    const hasOnlineDevice = Boolean(
      selectedSerial &&
        devices.some((d) => d.serial === selectedSerial && phonePath(d) === "adb"),
    );
    const chosen = selectedSerial ? sessionFor(sessions, selectedSerial) : undefined;
    const activeSession = chosen ?? sessions[0];
    const isRecording = Boolean(chosen?.recording_path);

    const toggleDnd = async (serial: string) => {
      const dnd = await phoneLinkDnd(serial);
      if (!dnd?.connected || !dnd.canSet) return setError(DND_ACCESS_LINE);
      if ((await phoneLinkSetDnd(serial, !dnd.on)) === "asked_on_phone") setError(DND_ASKED_LINE);
    };

    const dndTarget = dndSerial(selectedSerial, devices, savedDevices);

    return buildCommands({
      selectedSerial,
      hasOnlineDevice,
      modes: paletteModes(selectedSerial, devices, savedDevices),
      hasActiveSession: Boolean(activeSession),
      isRecording,
      kvmRunning,
      kvmHasPeers,
      switchTab: setActiveTab,
      startMode: (mode: MirrorMode) => {
        const store = useAppStore.getState();
        store.setCurrentMode(mode);
        if (mode === "camera") store.openModePanel("camera");
        setActiveTab("devices");
        if (!selectedSerial) return;
        // Without debugging, a phone that allows it opens in the screen window (SPEC-45).
        const linked = paletteModes(selectedSerial, devices, savedDevices).some((c) => c.id === mode && c.link);
        const companionId = resolveDeviceTarget(selectedSerial, devices, savedDevices).device?.companion?.deviceId;
        if (linked && companionId) {
          if (mode === "flex") return void flexLinkOpen(companionId).catch((e) => setError(String(e)));
          const sound = !useAppStore.getState().modeDefaults.mirror.noAudio;
          return void screenOpen(companionId, sound).catch((e) => setError(String(e)));
        }
        // As the Devices page starts it: a saved phone that is offline is connected first.
        if (mode !== "camera") void launchSelected(mode);
      },
      stopMirroring: () => {
        if (!activeSession) return;
        void stopMirror(activeSession.id).catch((err) => setError(String(err)));
      },
      startAudioOnly: () => {
        if (!selectedSerial) return;
        const id = resolveDeviceTarget(selectedSerial, devices, savedDevices).device?.companion?.deviceId;
        if (!id) {
          setError("Audio only needs the Companion on this phone.");
          return;
        }
        setActiveTab("devices");
        void phoneSoundStart(id).catch((e) => setError(String(e)));
      },
      toggleRecording: () => {
        if (!selectedSerial) return;
        const id = sessionIdFor(sessions, selectedSerial);
        const named: [] | [string] = id ? [id] : [];
        const op = isRecording
          ? stopRecording(selectedSerial, ...named)
          : startRecording(selectedSerial, ...named);
        void op.then(upsertSession).catch((err) => setError(String(err)));
      },
      openLinkOnPhone: (urlArg?: string) => {
        if (!selectedSerial) return;
        void (async () => {
          let url = urlArg?.trim() || "";
          if (!url) {
            try {
              const clip = (await navigator.clipboard.readText()).trim();
              if (/^(https?:\/\/|geo:|mailto:)/i.test(clip)) url = clip;
            } catch {
              // clipboard unavailable
            }
          }
          if (!url) return;
          await openUrlOnDevice(selectedSerial, url);
          logActivity({ kind: "device", title: "Opened link on phone", detail: url });
        })().catch((err) => setError(String(err)));
      },
      hasCompanion: dndTarget !== null,
      togglePhoneDnd: () => {
        if (dndTarget) void toggleDnd(dndTarget).catch((e) => setError(String(e)));
      },
      takeScreenshot: () => {
        if (!selectedSerial) return;
        void (async () => {
          const { transferFolders, defaultTransferFolders } = useAppStore.getState();
          let destFile: string | null = null;
          if (transferFolders.askWhereToSave) {
            const safeSerial = selectedSerial.replace(/[^a-zA-Z0-9_-]/g, "_") || "device";
            const dir =
              transferFolders.receiveDir || defaultTransferFolders.defaultReceiveDir || "";
            const defaultFileName = `Screenshot_${safeSerial}_${Date.now()}.png`;
            const defaultPath = dir
              ? `${dir.replace(/[\\/]+$/, "")}\\${defaultFileName}`
              : defaultFileName;
            const picked = await saveDialog({
              defaultPath,
              filters: [{ name: "PNG Image", extensions: ["png"] }],
            });
            if (!picked) return;
            destFile = picked;
          }
          const res = await saveScreenshot(selectedSerial, destFile);
          logActivity({
            kind: "screenshot",
            title: "Screenshot saved",
            detail: res.savedPath,
          });
          const actualDir = res.savedPath.replace(/[\\/][^\\/]+$/, "") || res.savedPath;
          const text = res.fallbackFrom
            ? `Could not save to "${res.fallbackFrom}" — saved to "${actualDir}" instead.`
            : "Screenshot saved";
          setToast({
            text,
            actionLabel: "Show in folder",
            onAction: () => {
              void revealItemInDir(res.savedPath).catch((err) => setError(String(err)));
            },
          });
          if (toastTimerRef.current) clearTimeout(toastTimerRef.current);
          toastTimerRef.current = setTimeout(() => setToast(null), 4500);
        })().catch((err) => setError(String(err)));
      },
      openPair: () => setPairOpen(true),
      openDoctor: () => openDoctor(selectedSerial),
      openTimeline: () => setTimelineOpen(true),
      checkForUpdates: () => {
        void useAppUpdateStore.getState().checkForUpdates();
      },
      toggleKvmServer: () => {
        const kvm = useKvmStore.getState();
        const enabled = kvm.status.allow_control ?? kvm.status.is_host_running;
        void kvm.setAllowControl(!enabled);
      },
      openUrlOnLinkedPc: (urlArg?: string) => {
        void (async () => {
          const normalized = normalizeOpenableUrl(urlArg ?? "");
          if (!normalized) return;
          await kvmOpenUrlOnLinked(normalized);
          logActivity({ kind: "device", title: "Opened URL on Linked PC", detail: normalized });
        })().catch((err) => setError(String(err)));
      },
      toggleAudioBridge: () => {
        const kvm = useKvmStore.getState();
        const next = !kvm.settings.continuityAudioBridge;
        kvm.updateSettings({ continuityAudioBridge: next });
        setToast({ text: next ? "Audio bridge enabled" : "Audio bridge disabled" });
        if (toastTimerRef.current) clearTimeout(toastTimerRef.current);
        toastTimerRef.current = setTimeout(() => setToast(null), 2500);
      },
    });
  }, [selectedSerial, devices, savedDevices, sessions, kvmRunning, kvmHasPeers, openDoctor, setTimelineOpen, setError]);

  return (
    <div className="relative flex h-screen w-screen flex-col overflow-hidden bg-ink-950 text-text">
      <AppHeader
        activeTab={activeTab}
        onTabChange={setActiveTab}
        onOpenPair={() => setPairOpen(true)}
        onOpenCommands={() => setPaletteOpen(true)}
      />

      {error && (
        <div className="popover-panel absolute top-16 left-1/2 -translate-x-1/2 z-50 w-11/12 max-w-xl rounded-lg border border-status-danger/40 bg-status-danger-bg px-3.5 py-2.5 text-xs text-status-danger shadow-elevated">
          <div className="flex items-start justify-between gap-2">
            <span className="font-mono">{error}</span>
            <div className="flex shrink-0 items-center gap-2">
              {error.includes(MSG_NEEDS_REPAIR) && (
                <button
                  type="button"
                  className="btn-tactile rounded bg-gold-400 px-2 py-0.5 text-[10px] font-bold uppercase text-ink-950 hover:bg-gold-600 cursor-pointer"
                  onClick={() => {
                    setError(null);
                    setErrorDetails(null);
                    setShowDetails(false);
                    setPairOpen(true);
                  }}
                >
                  {PAIR_WIRELESS_LABEL}
                </button>
              )}
              <button
                className="btn-tactile shrink-0 text-[10px] uppercase font-bold underline opacity-85 hover:opacity-100 cursor-pointer"
                onClick={() => {
                  setError(null);
                  setErrorDetails(null);
                  setShowDetails(false);
                }}
              >
                dismiss
              </button>
            </div>
          </div>
          {errorDetails && (
            <div className="mt-1">
              <button
                className="btn-tactile text-[10px] underline opacity-85 hover:opacity-100 cursor-pointer"
                onClick={() => setShowDetails((v) => !v)}
              >
                {showDetails ? "Hide technical log" : "Show technical log"}
              </button>
              {showDetails && (
                <pre className="mt-1 max-h-40 overflow-auto whitespace-pre-wrap rounded bg-ink-950 p-2 font-mono text-[10px] text-status-danger">
                  {errorDetails}
                </pre>
              )}
            </div>
          )}
        </div>
      )}

      <main className="relative flex flex-1 overflow-hidden">
        {activeTab === "devices" && (
          <StudioDeck
            onOpenPair={() => setPairOpen(true)}
            onViewPhoneDetails={(serial) => {
              setSelectedPhoneSerial(serial);
              setPhoneSubTab("overview");
              setActiveTab("phone");
            }}
          />
        )}
        {activeTab === "phone" && (
          <PhoneView
            subTab={phoneSubTab}
            onSubTabChange={setPhoneSubTab}
            selectedSerial={selectedPhoneSerial ?? activePhoneSerial}
            onSelectSerial={setSelectedPhoneSerial}
            notifications={phoneNotifications}
            onRefreshNotifications={() => {
              if (activePhoneSerial) void phoneRepublishNotifications(activePhoneSerial).catch(() => {});
            }}
            onOpenPair={() => setPairOpen(true)}
            onOpenSettings={() => {
              setSettingsFocusTarget({
                section: "general",
                anchorId: "settings-phone-notifications-money",
                nonce: Date.now(),
              });
              setActiveTab("settings");
            }}
          />
        )}
        {activeTab === "computers" && <ComputersView />}
        {activeTab === "settings" && (
          <div className="flex flex-1 flex-col overflow-y-auto bg-ink-950 p-6 max-w-5xl mx-auto w-full">
            <SettingsPanel
              onOpenComputers={() => setActiveTab("computers")}
              focusTarget={settingsFocusTarget}
              target={settingsTarget}
            />
          </div>
        )}
      </main>

      {pairOpen && <PairDialog onClose={() => setPairOpen(false)} />}
      <CommandPalette
        open={paletteOpen}
        onClose={() => setPaletteOpen(false)}
        commands={paletteCommands}
      />
      <ConnectionDoctor />
      <TimelineDrawer />
      <UpdateModal />
      {toast && (
        <div
          className={`popover-panel absolute bottom-4 left-1/2 -translate-x-1/2 z-50 flex items-center gap-2.5 whitespace-nowrap rounded-lg bg-ink-800 border border-gold-400/50 px-3 py-1.5 text-xs text-gold-400 shadow-elevated ${
            toast.actionLabel ? "pointer-events-auto" : "pointer-events-none"
          }`}
          style={{ "--transform-origin": "bottom center" } as React.CSSProperties}
        >
          <span>{toast.text}</span>
          {toast.actionLabel && toast.onAction && (
            <button
              type="button"
              onClick={() => {
                toast.onAction?.();
                setToast(null);
              }}
              className="btn-tactile rounded border border-gold-400/50 bg-ink-950 px-2 py-0.5 text-[11px] font-semibold text-gold-400 hover:bg-ink-900 cursor-pointer"
            >
              {toast.actionLabel}
            </button>
          )}
        </div>
      )}
    </div>
  );
}

export default App;
