import { create } from "zustand";
import type {
  ContinuityNotice,
  AutoLinkPrefs,
  DiscoveredPeer,
  EdgeSide,
  KvmActivityItem,
  KvmAudioStatePayload,
  KvmContinuityNoticePayload,
  KvmSettingsConfig,
  KvmSnapshot,
  KvmStatus,
  KvmTransferProgressPayload,
  LinkedMuteState,
  MonitorDisplay,
  ScreenRect,
  TopologyConfig,
  TrustedPeerInfo,
} from "@/types/kvm";
import {
  kvmGetStatus,
  kvmSetAllowControl,
  kvmStartServer,
  kvmStopServer,
  kvmGetDiscoveredPeers,
  kvmListTrusted,
  kvmLink,
  kvmUnlink,
  kvmForgetPeer,
  kvmSetAutoLink,
  kvmSetLayout,
  kvmState,
  kvmSetPairingOpen,
  kvmDismissLayoutNotice,
  kvmEmergencyRelease,
  kvmSendFile,
  kvmUpdateSettings,
  kvmGetAudioState,
  listenKvmTransferProgress,
  listenKvmAudioState,
  listenKvmContinuityNotice,
} from "@/services/kvmService";
import { listen } from "@tauri-apps/api/event";
import {
  doesSecureStateClearNotice,
  type SecureStateSnapshot,
} from "@/components/desktop/transferBarReducer";
import { logActivity } from "./activityStore";
import { unionRect as layoutUnionRect } from "@/components/computers/topologyLayout";
import { loadKvmPrefs } from "./kvmPrefs";
import kvmDefaultSettings from "@/lib/kvmDefaultSettings.json";

export function unionRect(monitors: MonitorDisplay[]): ScreenRect {
  return layoutUnionRect(monitors);
}

export interface KvmState {
  status: KvmStatus;
  discoveredPeers: DiscoveredPeer[];
  trustedPeers: TrustedPeerInfo[];
  topology: TopologyConfig;
  selectedPeer: DiscoveredPeer | null;
  isPairingModalOpen: boolean;
  isLoading: boolean;
  error: string | null;

  settings: KvmSettingsConfig;
  activityFeed: KvmActivityItem[];
  cursorPos: { normX: number; normY: number } | null;
  monitorChangeNotice: string | null;
  continuityTransfers: KvmTransferProgressPayload[];
  continuityNotice: ContinuityNotice | null;
  audioState: KvmAudioStatePayload;
  /** "Link automatically", per paired PC. */
  autoLink: AutoLinkPrefs;
  /** The side a new PC goes to. */
  placement: EdgeSide;
  /** PCs automatic tries gave up on, with the reason shown on their card. */
  autoLinkBlocked: Record<string, string>;

  setAutoLink: (computerId: string, enabled: boolean) => void;
  init: () => Promise<void>;
  refreshStatus: () => Promise<void>;
  dismissMonitorChangeNotice: () => void;
  dismissContinuityNotice: () => void;
  dismissTransferProgress: (id: string) => void;
  setAllowControl: (enabled: boolean) => Promise<void>;
  startServer: () => Promise<void>;
  stopServer: () => Promise<void>;
  refreshDiscovered: () => Promise<void>;
  refreshTrusted: () => Promise<void>;
  connectPeer: (peer: DiscoveredPeer) => Promise<void>;
  disconnectPeer: () => Promise<void>;
  forgetPeer: (computerId: string) => Promise<void>;
  /** `userChoice`: the user placed the screens (drag or preset), so remember it. */
  setTopology: (topology: TopologyConfig, opts?: { userChoice?: boolean }) => Promise<void>;
  emergencyRelease: () => Promise<void>;
  sendFile: (filePath: string) => Promise<void>;
  openPairingModal: (peer?: DiscoveredPeer) => void;
  closePairingModal: () => void;
  setError: (err: string | null) => void;
  updateSettings: (partial: Partial<KvmSettingsConfig>) => void;
  addActivity: (item: KvmActivityItem) => void;
  updateActivityProgress: (
    id: string,
    progress: number,
    status?: "syncing" | "completed" | "error"
  ) => void;
  setCursorPos: (pos: { normX: number; normY: number } | null) => void;
  reset: () => void;
}

const defaultStatus: KvmStatus = {
  is_host_running: false,
  allow_control: false,
  port: 4177,
  security_pin: "",
  connected_peers: [],
  is_input_trapped: false,
  active_target_id: undefined,
  linked_peer: null,
  local_name: "This PC",
  local_id: "local-host",
  screen_width: 0,
  screen_height: 0,
  monitors: [],
  peers: [],
};

// The same file Rust tests its defaults against.
const defaultSettings = kvmDefaultSettings as KvmSettingsConfig;

export function reduceTransferProgress(
  transfers: KvmTransferProgressPayload[],
  payload: KvmTransferProgressPayload
): KvmTransferProgressPayload[] {
  const pct =
    payload.state === "awaiting_fetch"
      ? 0
      : Math.max(0, Math.min(100, Math.round(payload.pct)));
  const item: KvmTransferProgressPayload = { ...payload, pct };
  const idx = transfers.findIndex((t) => t.id === payload.id);
  if (idx >= 0) {
    const next = [...transfers];
    next[idx] = item;
    return next;
  }
  return [...transfers, item];
}

export function removeTransferProgress(
  transfers: KvmTransferProgressPayload[],
  id: string
): KvmTransferProgressPayload[] {
  return transfers.filter((t) => t.id !== id);
}

export function reduceContinuityNotice(
  _current: ContinuityNotice | null,
  payload: KvmContinuityNoticePayload,
  now = Date.now()
): ContinuityNotice | null {
  const text = payload.text.trim();
  if (!text) return null;
  const notice: ContinuityNotice = {
    id: `notice-${now}`,
    text,
    timestamp: now,
  };
  if (
    typeof payload.minDurationMs === "number" &&
    Number.isFinite(payload.minDurationMs) &&
    payload.minDurationMs > 0
  ) {
    notice.minDurationMs = payload.minDurationMs;
    notice.expiresAt = now + payload.minDurationMs;
  }
  if (payload.condition) {
    notice.condition = payload.condition;
    notice.conditionCleared = false;
    if (notice.expiresAt === undefined) {
      notice.minDurationMs = 6000;
      notice.expiresAt = now + 6000;
    }
  }
  return notice;
}

/**
 * Mark a conditional continuity notice cleared, expiring it immediately if its
 * minimum display duration has already elapsed.
 */
export function applyContinuityNoticeConditionClear(
  current: ContinuityNotice | null,
  matches: (condition: NonNullable<ContinuityNotice["condition"]>) => boolean,
  now = Date.now()
): ContinuityNotice | null {
  if (!current?.condition) return current;
  if (!matches(current.condition)) return current;
  const expiresAt = current.expiresAt ?? current.timestamp + (current.minDurationMs ?? 4000);
  if (now >= expiresAt) {
    return null;
  }
  return {
    ...current,
    conditionCleared: true,
  };
}

const VALID_LINKED_MUTES: readonly LinkedMuteState[] = [
  "unsupported",
  "muted",
  "unmuted",
  "unknown",
];

export function reduceAudioState(
  current: KvmAudioStatePayload,
  payload: KvmAudioStatePayload
): KvmAudioStatePayload {
  const level = Number.isFinite(payload.level)
    ? Math.max(0, Math.min(1, payload.level))
    : 0;
  const linkedMute: LinkedMuteState =
    payload.linkedMute && VALID_LINKED_MUTES.includes(payload.linkedMute)
      ? payload.linkedMute
      : (current.linkedMute ?? "unknown");
  return {
    streaming: Boolean(payload.streaming),
    level,
    linkedMute,
  };
}

const defaultTopology: TopologyConfig = {
  computers: [
    {
      id: "local-host",
      name: "This PC",
      is_local: true,
      bounds: { x: 0, y: 0, width: 0, height: 0 },
      monitors: [],
    },
  ],
  links: [],
  remote_origin: null,
};

let eventListening = false;
/** The message a failed status poll showed: only that one goes with the next good poll. */
let pollError: string | null = null;
/** A failed save is shown once, not again with every snapshot. */
let shownSaveError: string | null = null;
/** Changes on their way to Rust, and those waiting for them: a slider sends many. */
let sendingSettings: Partial<KvmSettingsConfig> | null = null;
let waitingSettings: Partial<KvmSettingsConfig> | null = null;

export const useKvmStore = create<KvmState>((set, get) => {
  const fail = (e: unknown) => set({ error: e instanceof Error ? e.message : String(e) });

  /** SPEC-38: what Rust holds about the link. The window only shows it. */
  const applySnapshot = (snapshot: KvmSnapshot) => {
    const { prefs, topology, saveError } = snapshot;
    set((state) => ({
      topology,
      ...(prefs
        ? {
            // A snapshot from before the newest changes must not undo them.
            settings: {
              ...defaultSettings,
              ...prefs.settings,
              ...sendingSettings,
              ...waitingSettings,
            },
            autoLink: prefs.autoLink,
            placement: prefs.placement,
          }
        : {}),
      autoLinkBlocked: snapshot.autoLinkBlocked,
      monitorChangeNotice: snapshot.layoutNotice,
      ...(saveError && saveError !== shownSaveError ? { error: saveError } : {}),
      // The PIN dialog is about a PC that is not linked yet.
      selectedPeer:
        state.isPairingModalOpen ||
        topology.computers.some((c) => !c.is_local && c.id === state.selectedPeer?.id)
          ? state.selectedPeer
          : null,
    }));
    shownSaveError = saveError;
  };

  /** One at a time: Rust may run two commands in either order. */
  const sendSettings = async () => {
    while (waitingSettings) {
      sendingSettings = waitingSettings;
      waitingSettings = null;
      await kvmUpdateSettings(sendingSettings).catch(fail);
    }
    sendingSettings = null;
  };

  return {
  status: defaultStatus,
  discoveredPeers: [],
  trustedPeers: [],
  topology: defaultTopology,
  selectedPeer: null,
  isPairingModalOpen: false,
  isLoading: false,
  error: null,
  settings: defaultSettings,
  activityFeed: [],
  cursorPos: null,
  monitorChangeNotice: null,
  continuityTransfers: [],
  continuityNotice: null,
  audioState: { streaming: false, level: 0, linkedMute: "unknown" },
  autoLink: {},
  placement: "right",
  autoLinkBlocked: {},

  dismissMonitorChangeNotice: () => {
    set({ monitorChangeNotice: null });
    void kvmDismissLayoutNotice().catch(fail);
  },
  dismissContinuityNotice: () => set({ continuityNotice: null }),
  dismissTransferProgress: (id: string) =>
    set((state) => ({
      continuityTransfers: removeTransferProgress(state.continuityTransfers, id),
    })),

  init: async () => {
    // Before the status: Rust has switched "Allow control" on by the time this answers.
    try {
      const loadedPrefs = await loadKvmPrefs();
      if (loadedPrefs) {
        const { prefs, error } = loadedPrefs;
        set({
          settings: { ...defaultSettings, ...prefs.settings },
          autoLink: prefs.autoLink,
          placement: prefs.placement,
          ...(error ? { error } : {}),
        });
      }
    } catch (e) {
      set({ error: e instanceof Error ? e.message : String(e) });
    }
    // Off again after a reload, on again when this view comes back with the dialog open.
    void kvmSetPairingOpen(get().isPairingModalOpen).catch(() => {});
    try {
      set({ trustedPeers: await kvmListTrusted().catch(() => [] as TrustedPeerInfo[]) });
      await get().refreshStatus();

      if (!eventListening && typeof window !== "undefined") {
        eventListening = true;
        // Sent by Rust after every change of the link.
        void listen<KvmSnapshot>("kvm-state", (event) => {
          applySnapshot(event.payload);
          void get().refreshStatus();
        });
        void listen<{ name: string; address: string }>("kvm-linked", (event) => {
          logActivity({
            kind: "kvm",
            title: `Connected KVM peer ${event.payload.name}`,
            detail: event.payload.address,
          });
        });
        for (const name of [
          "kvm-peer-connected",
          "kvm-peer-disconnected",
          "kvm-monitors-changed",
        ]) {
          void listen<unknown>(name, () => {
            void get().refreshStatus();
          });
        }
        // Both roles emit these events: a controller leaves/returns, a receiver is entered/left.
        void listen<string>("kvm-cursor-enter", () => {
          set((state) =>
            state.status.controller_edge
              ? { status: { ...state.status, is_input_trapped: true } }
              : { status: { ...state.status, receiver_entered: true } }
          );
        });
        void listen<string>("kvm-cursor-return", () => {
          set((state) => ({
            status: { ...state.status, is_input_trapped: false, receiver_entered: false },
            cursorPos: null,
          }));
        });
        void listen<{ norm_x: number; norm_y: number }>("kvm-cursor-pos", (event) => {
          set({ cursorPos: { normX: event.payload.norm_x, normY: event.payload.norm_y } });
        });
        void listen<KvmActivityItem>("kvm-activity", (event) => {
          get().addActivity(event.payload);
        });
        const staleDragTimers = new Map<string, ReturnType<typeof setTimeout>>();
        void listenKvmTransferProgress((payload) => {
          const prevTimer = staleDragTimers.get(payload.id);
          if (prevTimer) {
            clearTimeout(prevTimer);
            staleDragTimers.delete(payload.id);
          }

          set((state) => ({
            continuityTransfers: reduceTransferProgress(state.continuityTransfers, payload),
          }));
          const isDone =
            payload.state === "done" ||
            (payload.state === undefined && payload.pct >= 100);
          const isFailedOrCancelled =
            payload.state === "failed" || payload.state === "cancelled";
          if (isDone || isFailedOrCancelled) {
            const delayMs = isDone ? 1500 : 4000;
            setTimeout(() => {
              const current = get().continuityTransfers.find(
                (t) => t.id === payload.id
              );
              if (!current) return;
              const stillTerminal =
                current.state === "done" ||
                current.state === "failed" ||
                current.state === "cancelled" ||
                (current.state === undefined && current.pct >= 100);
              if (stillTerminal) {
                get().dismissTransferProgress(payload.id);
              }
            }, delayMs);
          } else if (
            payload.kind === "drag" &&
            payload.state === "active" &&
            payload.pct >= 100
          ) {
            const timer = setTimeout(() => {
              staleDragTimers.delete(payload.id);
              const current = get().continuityTransfers.find(
                (t) => t.id === payload.id
              );
              if (
                current &&
                current.kind === "drag" &&
                current.state === "active" &&
                current.pct >= 100
              ) {
                get().dismissTransferProgress(payload.id);
              }
            }, 15_000);
            staleDragTimers.set(payload.id, timer);
          }
        });
        void listenKvmAudioState((payload) => {
          set((state) => ({
            audioState: reduceAudioState(state.audioState, payload),
          }));
        });
        void listenKvmContinuityNotice((payload) => {
          const next = reduceContinuityNotice(get().continuityNotice, payload);
          set({ continuityNotice: next });
          if (next) {
            const id = next.id;
            const waitMs = next.minDurationMs ?? 4000;
            setTimeout(() => {
              const cur = get().continuityNotice;
              if (cur?.id === id && (!cur.condition || cur.conditionCleared)) {
                set({ continuityNotice: null });
              }
            }, waitMs);
          }
        });
        void listen<SecureStateSnapshot>("secure-state", (e) => {
          set((state) => ({
            continuityNotice: applyContinuityNoticeConditionClear(
              state.continuityNotice,
              (c) => doesSecureStateClearNotice(c, e.payload)
            ),
          }));
        });
        void listen<{ serial: string }>("session-exited", (e) => {
          set((state) => ({
            continuityNotice: applyContinuityNoticeConditionClear(
              state.continuityNotice,
              (c) => c.serial === e.payload.serial
            ),
          }));
        });
        void listen<{ id?: string }>("kvm-continuity-notice-dismissed", (e) => {
          const cur = get().continuityNotice;
          if (cur && (!e.payload?.id || cur.id === e.payload.id)) {
            set({ continuityNotice: null });
          }
        });
        void kvmGetAudioState()
          .then((audioState) =>
            set((state) => ({
              audioState: reduceAudioState(state.audioState, audioState),
            }))
          )
          .catch(() => {});
      }
    } catch {
      // best-effort
    }
  },

  refreshStatus: async () => {
    try {
      const [status, snapshot] = await Promise.all([kvmGetStatus(), kvmState()]);
      applySnapshot(snapshot);
      set((state) => ({ status, error: state.error === pollError ? null : state.error }));
    } catch (e) {
      pollError = e instanceof Error ? e.message : String(e);
      set({ error: pollError });
    }
  },

  setAllowControl: async (enabled: boolean) => {
    set({ isLoading: true, error: null });
    try {
      const status = await kvmSetAllowControl(enabled);
      set({ status, isLoading: false });
    } catch (e) {
      set({ error: e instanceof Error ? e.message : String(e), isLoading: false });
    }
  },

  startServer: async () => {
    set({ isLoading: true, error: null });
    try {
      const status = await kvmStartServer();
      set({ status, isLoading: false });
    } catch (e) {
      set({ error: e instanceof Error ? e.message : String(e), isLoading: false });
    }
  },

  stopServer: async () => {
    set({ isLoading: true, error: null });
    try {
      await kvmStopServer();
      const status = await kvmGetStatus();
      set({ status, isLoading: false });
    } catch (e) {
      set({ error: e instanceof Error ? e.message : String(e), isLoading: false });
    }
  },

  refreshDiscovered: async () => {
    try {
      const peers = await kvmGetDiscoveredPeers();
      set({ discoveredPeers: peers });
    } catch {
      // silent
    }
  },

  refreshTrusted: async () => {
    try {
      const trustedPeers = await kvmListTrusted();
      set({ trustedPeers });
    } catch {
      // silent
    }
  },

  connectPeer: async (peer: DiscoveredPeer) => {
    set({ isLoading: true, error: null });
    try {
      await kvmLink(peer);
      await get().refreshStatus();
      // A typed IP has a made-up id until the other PC has answered.
      const linked = get().topology.computers.find((c) => !c.is_local);
      set({
        selectedPeer: linked ? { ...peer, id: linked.id, name: linked.name } : peer,
        isLoading: false,
      });
    } catch (e) {
      set({ error: e instanceof Error ? e.message : String(e), isLoading: false });
    }
  },

  setAutoLink: (computerId: string, enabled: boolean) => {
    const prefs = get().autoLink;
    set({
      autoLink: {
        ...prefs,
        [computerId]: { enabled, lastLinked: prefs[computerId]?.lastLinked ?? 0 },
      },
    });
    shownSaveError = null;
    void kvmSetAutoLink(computerId, enabled).catch(fail);
  },

  disconnectPeer: async () => {
    set({ isLoading: true, error: null });
    try {
      // An automatic link selects nothing: the topology names the PC.
      const name =
        get().selectedPeer?.name ?? get().topology.computers.find((c) => !c.is_local)?.name;
      await kvmUnlink();
      set({ selectedPeer: null, cursorPos: null });
      await get().refreshStatus();
      set({ isLoading: false });
      logActivity({ kind: "kvm", title: name ? `Unlinked ${name}` : "Unlinked PC" });
    } catch (e) {
      set({ error: e instanceof Error ? e.message : String(e), isLoading: false });
    }
  },

  forgetPeer: async (computerId: string) => {
    set({ isLoading: true, error: null });
    try {
      await kvmForgetPeer(computerId);
      const trustedPeers = await kvmListTrusted().catch(() => get().trustedPeers);
      set((state) => ({
        trustedPeers,
        selectedPeer: state.selectedPeer?.id === computerId ? null : state.selectedPeer,
        isLoading: false,
      }));
      await get().refreshStatus();
    } catch (e) {
      set({ error: e instanceof Error ? e.message : String(e), isLoading: false });
    }
  },

  setTopology: async (topology: TopologyConfig, opts) => {
    const userChoice = opts?.userChoice ?? false;
    set({ topology, ...(userChoice ? { error: null } : {}) });
    if (userChoice) shownSaveError = null;
    try {
      await kvmSetLayout(topology, userChoice);
      await get().refreshStatus();
    } catch (e) {
      fail(e);
    }
  },

  emergencyRelease: async () => {
    try {
      await kvmEmergencyRelease();
      const status = await kvmGetStatus();
      set({ status, cursorPos: null });
    } catch (e) {
      set({ error: e instanceof Error ? e.message : String(e) });
    }
  },

  sendFile: async (filePath: string) => {
    set({ error: null });
    try {
      await kvmSendFile(filePath);
    } catch (e) {
      set({ error: e instanceof Error ? e.message : String(e) });
    }
  },

  openPairingModal: (peer?: DiscoveredPeer) => {
    set({ isPairingModalOpen: true, selectedPeer: peer ?? null });
    void kvmSetPairingOpen(true).catch(() => {});
  },

  closePairingModal: () => {
    set({ isPairingModalOpen: false });
    void kvmSetPairingOpen(false).catch(() => {});
  },

  setError: (err) => set({ error: err }),

  updateSettings: (partial) => {
    set({ settings: { ...get().settings, ...partial } });
    // Rust keeps the file and applies what changed, also to a live link.
    waitingSettings = { ...waitingSettings, ...partial };
    if (!sendingSettings) void sendSettings();
  },

  addActivity: (item) => {
    set((state) => ({
      activityFeed: [item, ...state.activityFeed.slice(0, 49)],
    }));
  },

  updateActivityProgress: (id, progress, status) => {
    set((state) => ({
      activityFeed: state.activityFeed.map((item) =>
        item.id === id
          ? {
              ...item,
              progressPercent: progress,
              ...(status ? { status } : {}),
            }
          : item
      ),
    }));
  },

  setCursorPos: (pos) => set({ cursorPos: pos }),

  reset: () => {
    shownSaveError = null;
    waitingSettings = null;
    set({
      status: defaultStatus,
      discoveredPeers: [],
      trustedPeers: [],
      topology: defaultTopology,
      selectedPeer: null,
      isPairingModalOpen: false,
      isLoading: false,
      error: null,
      activityFeed: [],
      cursorPos: null,
      monitorChangeNotice: null,
      continuityTransfers: [],
      continuityNotice: null,
      audioState: { streaming: false, level: 0, linkedMute: "unknown" },
      autoLink: {},
      placement: "right",
      autoLinkBlocked: {},
    });
  },
  };
});
