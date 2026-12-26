import { create } from "zustand";
import type {
  AutoLinkPrefs,
  DiscoveredPeer,
  EdgeSide,
  KvmActivityItem,
  KvmAudioStatePayload,
  KvmSettingsConfig,
  KvmSnapshot,
  KvmStatus,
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
  listenKvmAudioState,
} from "@/services/kvmService";
import { listen } from "@tauri-apps/api/event";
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
  audioState: { streaming: false, level: 0, linkedMute: "unknown" },
  autoLink: {},
  placement: "right",
  autoLinkBlocked: {},

  dismissMonitorChangeNotice: () => {
    set({ monitorChangeNotice: null });
    void kvmDismissLayoutNotice().catch(fail);
  },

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
        void listenKvmAudioState((payload) => {
          set((state) => ({
            audioState: reduceAudioState(state.audioState, payload),
          }));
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
      audioState: { streaming: false, level: 0, linkedMute: "unknown" },
      autoLink: {},
      placement: "right",
      autoLinkBlocked: {},
    });
  },
  };
});
