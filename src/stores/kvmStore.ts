import { create } from "zustand";
import type {
  ComputerNode,
  ContinuityNotice,
  DiscoveredPeer,
  EdgeSide,
  KvmActivityItem,
  KvmAudioStatePayload,
  KvmContinuityNoticePayload,
  KvmSettingsConfig,
  KvmStatus,
  KvmTransferProgressPayload,
  LinkedMuteState,
  MonitorDisplay,
  ScreenRect,
  TopologyConfig,
  TopologyLink,
  TrustedPeerInfo,
} from "@/types/kvm";
import {
  kvmGetStatus,
  kvmSetAllowControl,
  kvmStartServer,
  kvmStopServer,
  kvmGetDiscoveredPeers,
  kvmListTrusted,
  kvmConnectPeer,
  kvmDisconnectPeer,
  kvmForgetPeer,
  kvmUpdateTopology,
  kvmEmergencyRelease,
  kvmSendFile,
  kvmSetSyncSettings,
  kvmSetDebugLog,
  kvmSetFilesSettings,
  kvmSetAudioSettings,
  kvmGetAudioState,
  kvmSetSessionSettings,
  kvmDebugNote,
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
import {
  computePresetOrigin,
  computeSeams,
  monitorLayoutSignature,
  normalizeMonitors,
  oppositeEdge,
  primarySeamSide,
  unionRect as layoutUnionRect,
} from "@/components/computers/topologyLayout";
import { applySavedLayout, forgetLayouts, saveLayout } from "./kvmLayouts";
import {
  autoSession,
  loadAutoLink,
  nextDial,
  noteFailure,
  saveAutoLink,
  type AutoLinkPrefs,
} from "./kvmAutoLink";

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
  /** PCs automatic tries gave up on, with the reason shown on their card. */
  autoLinkBlocked: Record<string, string>;

  setAutoLink: (computerId: string, enabled: boolean) => void;
  markUnlinked: (computerId: string) => void;
  autoLinkTick: () => Promise<void>;
  init: () => Promise<void>;
  refreshStatus: () => Promise<void>;
  dismissMonitorChangeNotice: () => void;
  dismissContinuityNotice: () => void;
  dismissTransferProgress: (id: string) => void;
  syncContinuitySettings: () => void;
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

const defaultSettings: KvmSettingsConfig = {
  edgeResistanceMs: 120,
  cornerDeadzonePx: 48,
  indicatorHud: true,
  indicatorHudCorner: "top-right",
  indicatorCanvasDot: true,
  syncClipboardText: true,
  syncClipboardImage: true,
  syncFileTransfer: true,
  debugLog: false,
  continuityDragDropExperimental: false,
  continuityFileClipboard: true,
  continuityStagingLimitMb: 2048,
  continuityClipPrefetchLimitMb: 100,
  continuityPointerScheme: false,
  continuityAudioBridge: false,
  continuityAudioVolume: 100,
  continuityMediaKeysFollowAudio: true,
  continuityMuteLinkedWhileBridging: true,
  continuityLockTogether: true,
  continuitySleepTogether: false,
  continuityOpenOnLinkedMenu: true,
};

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

export function parseSavedSettings(raw: string | null): KvmSettingsConfig {
  if (!raw) return defaultSettings;
  try {
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      return defaultSettings;
    }
    const { continuityDragDrop: _legacyDragDrop, ...rest } = parsed;
    return { ...defaultSettings, ...rest } as KvmSettingsConfig;
  } catch {
    return defaultSettings;
  }
}

function loadSavedSettings(): KvmSettingsConfig {
  if (typeof window === "undefined") return defaultSettings;
  try {
    return parseSavedSettings(localStorage.getItem("anyleap_kvm_settings"));
  } catch {
    return defaultSettings;
  }
}

function saveSettings(settings: KvmSettingsConfig) {
  if (typeof window === "undefined") return;
  try {
    localStorage.setItem("anyleap_kvm_settings", JSON.stringify(settings));
  } catch {
    // ignore
  }
}

export function loadAllowControl(): boolean {
  if (typeof window === "undefined") return true;
  try {
    const raw = localStorage.getItem("anyleap_kvm_allow_control");
    if (raw === null) return true;
    return raw !== "false";
  } catch {
    return true;
  }
}

export function saveAllowControl(enabled: boolean) {
  if (typeof window === "undefined") return;
  try {
    localStorage.setItem("anyleap_kvm_allow_control", String(enabled));
  } catch {
    // ignore
  }
}

function loadSavedPlacement(): EdgeSide {
  if (typeof window === "undefined") return "right";
  try {
    const raw = localStorage.getItem("anyleap_kvm_placement");
    if (raw === "left" || raw === "right" || raw === "top" || raw === "bottom") {
      return raw;
    }
  } catch {}
  return "right";
}

function savePlacement(placement: EdgeSide) {
  if (typeof window === "undefined") return;
  try {
    localStorage.setItem("anyleap_kvm_placement", placement);
  } catch {}
}

function mergePeers(existing: ComputerNode[], statusPeers: ComputerNode[] | undefined): ComputerNode[] {
  const local = existing.find((c) => c.is_local) || existing[0];
  const prevMap = new Map<string, ComputerNode>();
  for (const c of existing) {
    if (!c.is_local) prevMap.set(c.id, c);
  }
  const nextRemotes: ComputerNode[] = [];
  for (const sp of statusPeers ?? []) {
    if (sp.is_local) continue;
    const prev = prevMap.get(sp.id);
    const bounds = sp.monitors && sp.monitors.length > 0 ? unionRect(sp.monitors) : sp.bounds;
    nextRemotes.push(prev ? { ...prev, ...sp, bounds } : { ...sp, bounds });
  }
  return [local, ...nextRemotes];
}

function pruneLinks(links: TopologyLink[], computers: ComputerNode[]): TopologyLink[] {
  const ids = new Set(computers.map((c) => c.id));
  return links.filter((l) => ids.has(l.from_id) && ids.has(l.to_id));
}

function reconcileTopologyOnStatus(params: {
  currentTopology: TopologyConfig;
  updatedPrimary: ComputerNode;
  computers: ComputerNode[];
  status: KvmStatus;
  settings: KvmSettingsConfig;
}): {
  topology: TopologyConfig;
  monitorChangeNotice: string | null;
  didMonitorFallback: boolean;
} {
  const { currentTopology, updatedPrimary, computers, status, settings } = params;
  const prevPrimary = currentTopology.computers.find((c) => c.is_local);
  const prevPeer = currentTopology.computers.find((c) => !c.is_local);
  const nextPeer = computers.find((c) => !c.is_local);
  const prunedLinks = pruneLinks(currentTopology.links, computers);

  if (!nextPeer) {
    return {
      topology: {
        computers,
        links: prunedLinks,
        remote_origin: null,
      },
      monitorChangeNotice: null,
      didMonitorFallback: false,
    };
  }

  const prevLocalSig = monitorLayoutSignature(prevPrimary?.monitors);
  const nextLocalSig = monitorLayoutSignature(updatedPrimary.monitors);
  const prevPeerSig = monitorLayoutSignature(prevPeer?.monitors);
  const nextPeerSig = monitorLayoutSignature(nextPeer.monitors);

  const samePeer = Boolean(prevPeer && prevPeer.id === nextPeer.id);
  const localChanged =
    samePeer && prevLocalSig !== "" && nextLocalSig !== "" && prevLocalSig !== nextLocalSig;
  const peerChanged =
    samePeer && prevPeerSig !== "" && nextPeerSig !== "" && prevPeerSig !== nextPeerSig;

  if (localChanged || peerChanged) {
    const prevSide: EdgeSide =
      currentTopology.links[0]?.from_edge ??
      (status.controller_edge === "left" ||
      status.controller_edge === "right" ||
      status.controller_edge === "top" ||
      status.controller_edge === "bottom"
        ? status.controller_edge
        : loadSavedPlacement());

    const mainMons = normalizeMonitors(updatedPrimary.monitors, updatedPrimary.bounds, "local");
    const peerMons = normalizeMonitors(nextPeer.monitors, nextPeer.bounds, "peer");
    const peerUnion = unionRect(peerMons);
    const saved =
      status.linked_peer?.role === "main"
        ? applySavedLayout(nextPeer.id, status.monitors ?? [], nextPeer.monitors ?? [])
        : null;
    const side = saved?.side ?? prevSide;
    const origin = saved?.origin ?? computePresetOrigin(mainMons, peerMons, prevSide);

    const updatedPeerNode: ComputerNode = {
      ...nextPeer,
      bounds: {
        x: origin.x + peerUnion.x,
        y: origin.y + peerUnion.y,
        width: peerUnion.width,
        height: peerUnion.height,
      },
    };
    const nextComputers = computers.map((c) => (c.is_local ? updatedPrimary : updatedPeerNode));
    const existingLink = prunedLinks[0];
    const nextLinks: TopologyLink[] = [
      {
        from_id: updatedPrimary.id,
        from_edge: side,
        to_id: updatedPeerNode.id,
        to_edge: oppositeEdge(side),
        offset_x: 0,
        offset_y: 0,
        deadzone_px: existingLink?.deadzone_px ?? settings.cornerDeadzonePx,
        resistance_ms: existingLink?.resistance_ms ?? settings.edgeResistanceMs,
      },
    ];

    const whoChanged =
      localChanged && peerChanged
        ? "both PCs"
        : localChanged
          ? "Main PC"
          : nextPeer.name;

    return {
      topology: {
        computers: nextComputers,
        links: nextLinks,
        remote_origin: origin,
      },
      monitorChangeNotice: saved
        ? null
        : `Display layout changed on ${whoChanged} — reset to ${side.toUpperCase()} preset.`,
      didMonitorFallback: true,
    };
  }

  return {
    topology: {
      computers,
      links: prunedLinks,
      remote_origin: currentTopology.remote_origin ?? status.remote_origin ?? null,
    },
    monitorChangeNotice: null,
    didMonitorFallback: false,
  };
}

let eventListening = false;
/** The message a failed status poll showed: only that one goes with the next good poll. */
let pollError: string | null = null;

export const useKvmStore = create<KvmState>((set, get) => {
  /**
   * The one link path, for the Link button and for automatic tries (`expectedId`).
   * Resolves false when an automatic try was overtaken by a link made by hand.
   */
  const linkPeer = async (peer: DiscoveredPeer, expectedId?: string): Promise<boolean> => {
    const seq = autoSession.manualSeq;
    const overtaken = () => expectedId !== undefined && autoSession.manualSeq !== seq;
    const peerIp = peer.ip;
    await (expectedId === undefined
      ? kvmConnectPeer(peerIp, peer.port)
      : kvmConnectPeer(peerIp, peer.port, expectedId));

    const latestStatus = await kvmGetStatus().catch(() => null);
    const status = latestStatus ?? get().status;
    if (overtaken()) return false;
    const currentTopology = get().topology;
    const primary = currentTopology.computers.find((c) => c.is_local) || currentTopology.computers[0];
    const primaryId = status.local_id || primary.id;

    const matchedRemote =
      latestStatus?.peers?.find((p) => !p.is_local && (p.address === peerIp || p.id === peer.id)) ??
      latestStatus?.peers?.find((p) => !p.is_local);

    const peerMonitors = matchedRemote?.monitors ?? [];
    const peerUnion =
      peerMonitors.length > 0
        ? unionRect(peerMonitors)
        : matchedRemote?.bounds ?? {
            x: 0,
            y: 0,
            width: peer.screen_w ?? 0,
            height: peer.screen_h ?? 0,
          };

    const savedPlacement = loadSavedPlacement();
    const peerId = matchedRemote?.id || peer.id;
    const peerName = matchedRemote?.name || peer.name;
    // The status is newer than the stored node: monitors may have changed while unlinked.
    const localMonitors =
      status.monitors && status.monitors.length > 0
        ? status.monitors
        : primary.monitors ?? [];
    const localUnion =
      localMonitors.length > 0 ? unionRect(localMonitors) : primary.bounds;
    const updatedPrimary: ComputerNode = {
      ...primary,
      id: primaryId,
      bounds: localUnion,
      monitors: localMonitors,
    };
    const saved = latestStatus
      ? applySavedLayout(peerId, latestStatus.monitors ?? [], peerMonitors)
      : null;
    const side = saved?.side ?? savedPlacement;
    const remoteOrigin =
      saved?.origin ??
      computePresetOrigin(
        normalizeMonitors(localMonitors, localUnion, "local"),
        normalizeMonitors(peerMonitors, peerUnion, "peer"),
        savedPlacement
      );

    const peerNode: ComputerNode = {
      id: peerId,
      name: peerName,
      is_local: false,
      address: peerIp,
      bounds: {
        x: remoteOrigin.x + peerUnion.x,
        y: remoteOrigin.y + peerUnion.y,
        width: peerUnion.width,
        height: peerUnion.height,
      },
      monitors: peerMonitors,
    };

    const updatedComputers = [updatedPrimary, peerNode];

    const settings = get().settings;
    const nextTopology: TopologyConfig = {
      computers: updatedComputers,
      links: [
        {
          from_id: primaryId,
          from_edge: side,
          to_id: peerId,
          to_edge: oppositeEdge(side),
          offset_x: 0,
          offset_y: 0,
          deadzone_px: settings.cornerDeadzonePx,
          resistance_ms: settings.edgeResistanceMs,
        },
      ],
      remote_origin: remoteOrigin,
    };

    await kvmUpdateTopology(nextTopology);
    // Re-read status so controller_edge reflects the capture just started.
    const afterStatus = await kvmGetStatus().catch(() => status);
    if (overtaken()) return false;
    set({
      status: afterStatus,
      topology: nextTopology,
      selectedPeer: { ...peer, id: peerId, name: peerName },
      monitorChangeNotice: null,
      error: null,
      // A try must not touch the flags of a link being made by hand.
      ...(expectedId === undefined ? { isLoading: false } : {}),
    });
    // Only Link lifts an Unlink: a try never dials an unlinked PC.
    if (expectedId === undefined) autoSession.unlinked.delete(peerId);
    autoSession.retry.delete(peerId);
    const prefs = get().autoLink;
    const autoLink = {
      ...prefs,
      [peerId]: { enabled: prefs[peerId]?.enabled ?? false, lastLinked: Date.now() },
    };
    saveAutoLink(autoLink);
    set({ error: null, autoLink });
    logActivity({
      kind: "kvm",
      title: `Connected KVM peer ${peerName}`,
      detail: peerIp,
    });
    return true;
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
  settings: loadSavedSettings(),
  activityFeed: [],
  cursorPos: null,
  monitorChangeNotice: null,
  continuityTransfers: [],
  continuityNotice: null,
  audioState: { streaming: false, level: 0, linkedMute: "unknown" },
  autoLink: loadAutoLink(),
  autoLinkBlocked: {},

  dismissMonitorChangeNotice: () => set({ monitorChangeNotice: null }),
  dismissContinuityNotice: () => set({ continuityNotice: null }),
  dismissTransferProgress: (id: string) =>
    set((state) => ({
      continuityTransfers: removeTransferProgress(state.continuityTransfers, id),
    })),

  syncContinuitySettings: () => {
    const s = get().settings;
    void kvmSetFilesSettings(
      s.continuityDragDropExperimental,
      s.continuityFileClipboard,
      s.continuityStagingLimitMb,
      s.continuityPointerScheme,
      s.continuityClipPrefetchLimitMb
    ).catch(() => {});
    void kvmSetAudioSettings(
      s.continuityAudioBridge,
      s.continuityAudioVolume,
      s.continuityMediaKeysFollowAudio,
      s.continuityMuteLinkedWhileBridging
    ).catch(() => {});
    void kvmSetSessionSettings(
      s.continuityLockTogether,
      s.continuitySleepTogether,
      s.continuityOpenOnLinkedMenu
    ).catch(() => {});
  },

  init: async () => {
    try {
      const [status, trustedPeers] = await Promise.all([
        kvmGetStatus(),
        kvmListTrusted().catch(() => [] as TrustedPeerInfo[]),
      ]);

      let fallbackTopology: TopologyConfig | null = null;
      set((state) => {
        const currentTopology = state.topology;
        const primary =
          currentTopology.computers.find((c) => c.is_local) ||
          currentTopology.computers[0];
        const localMonitors = status.monitors || [];
        const localUnion =
          localMonitors.length > 0
            ? unionRect(localMonitors)
            : {
                x: 0,
                y: 0,
                width: status.screen_width ?? 0,
                height: status.screen_height ?? 0,
              };

        const updatedPrimary: ComputerNode = {
          ...primary,
          id: status.local_id || primary.id,
          name: status.local_name ? `${status.local_name} (This PC)` : "This PC",
          bounds: localUnion,
          monitors: localMonitors,
        };

        const computers = mergePeers(
          [updatedPrimary, ...currentTopology.computers.filter((c) => !c.is_local)],
          status.peers
        );
        const reconciled = reconcileTopologyOnStatus({
          currentTopology,
          updatedPrimary,
          computers,
          status,
          settings: state.settings,
        });
        if (reconciled.didMonitorFallback) {
          fallbackTopology = reconciled.topology;
        }

        return {
          status,
          trustedPeers,
          topology: reconciled.topology,
          ...(reconciled.didMonitorFallback
            ? { monitorChangeNotice: reconciled.monitorChangeNotice }
            : !computers.some((c) => !c.is_local)
              ? { monitorChangeNotice: null }
              : {}),
        };
      });

      if (fallbackTopology) {
        void kvmUpdateTopology(fallbackTopology).catch(() => {});
      }

      if (!eventListening && typeof window !== "undefined") {
        eventListening = true;
        void listen<string>("kvm-peer-connected", () => {
          void get().refreshStatus();
        });
        void listen<unknown>("kvm-monitors-changed", () => {
          void get().refreshStatus();
        });
        // Sent before "kvm-peer-disconnected" when a user ended the link on the other PC.
        void listen<string>("kvm-peer-unlinked", (event) => {
          get().markUnlinked(event.payload);
        });
        void listen<string | null>("kvm-peer-disconnected", (event) => {
          const disconnectedId = typeof event.payload === "string" ? event.payload : null;
          const cur = get().topology;
          const primaryNode = cur.computers.find((c) => c.is_local) || cur.computers[0];
          if (disconnectedId) {
            const nextComputers = cur.computers.filter(
              (c) => c.is_local || c.id !== disconnectedId
            );
            const hasRemote = nextComputers.some((c) => !c.is_local);
            set((state) => ({
              selectedPeer: state.selectedPeer?.id === disconnectedId ? null : state.selectedPeer,
              monitorChangeNotice: hasRemote ? state.monitorChangeNotice : null,
              topology: {
                computers: nextComputers,
                links: cur.links.filter(
                  (l) => l.from_id !== disconnectedId && l.to_id !== disconnectedId
                ),
                remote_origin: hasRemote ? cur.remote_origin ?? null : null,
              },
            }));
          } else {
            set({
              selectedPeer: null,
              monitorChangeNotice: null,
              topology: {
                computers: [primaryNode],
                links: [],
                remote_origin: null,
              },
            });
          }
          void get().refreshStatus();
        });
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
      const status = await kvmGetStatus();
      let fallbackTopology: TopologyConfig | null = null;
      set((state) => {
        const currentTopology = state.topology;
        const primary =
          currentTopology.computers.find((c) => c.is_local) ||
          currentTopology.computers[0];
        const localMonitors = status.monitors ?? primary.monitors ?? [];
        const localUnion =
          localMonitors.length > 0
            ? unionRect(localMonitors)
            : primary.bounds;
        const updatedPrimary: ComputerNode = {
          ...primary,
          id: status.local_id || primary.id,
          name: status.local_name
            ? `${status.local_name} (This PC)`
            : primary.name,
          bounds: localUnion,
          monitors: localMonitors,
        };
        const updatedComputers = mergePeers(
          [updatedPrimary, ...currentTopology.computers.filter((c) => !c.is_local)],
          status.peers
        );
        const reconciled = reconcileTopologyOnStatus({
          currentTopology,
          updatedPrimary,
          computers: updatedComputers,
          status,
          settings: state.settings,
        });
        if (reconciled.didMonitorFallback) {
          fallbackTopology = reconciled.topology;
        }
        const selectedStillPresent =
          state.selectedPeer &&
          reconciled.topology.computers.some(
            (c) => !c.is_local && c.id === state.selectedPeer?.id
          );

        return {
          status,
          error: state.error === pollError ? null : state.error,
          selectedPeer: selectedStillPresent ? state.selectedPeer : null,
          topology: reconciled.topology,
          ...(reconciled.didMonitorFallback
            ? { monitorChangeNotice: reconciled.monitorChangeNotice }
            : !reconciled.topology.computers.some((c) => !c.is_local)
              ? { monitorChangeNotice: null }
              : {}),
        };
      });
      if (fallbackTopology) {
        await kvmUpdateTopology(fallbackTopology).catch(() => {});
      }
    } catch (e) {
      pollError = e instanceof Error ? e.message : String(e);
      set({ error: pollError });
    }
  },

  setAllowControl: async (enabled: boolean) => {
    saveAllowControl(enabled);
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
    autoSession.unlinked.delete(peer.id);
    set({ isLoading: true, error: null });
    const trying = autoSession.trying;
    if (trying && (trying.id === peer.id || trying.ip === peer.ip)) {
      // Dialling the same PC twice would end the first session as an Unlink.
      if (await trying.done) {
        set({ isLoading: false });
        return;
      }
    } else {
      autoSession.manualSeq++;
    }
    try {
      await linkPeer(peer);
      const linkedId = get().selectedPeer?.id ?? peer.id;
      const { [linkedId]: _cleared, ...autoLinkBlocked } = get().autoLinkBlocked;
      set({ autoLinkBlocked });
    } catch (e) {
      set({ error: e instanceof Error ? e.message : String(e), isLoading: false });
    }
  },

  setAutoLink: (computerId: string, enabled: boolean) => {
    const prefs = get().autoLink;
    const autoLink = {
      ...prefs,
      [computerId]: { enabled, lastLinked: prefs[computerId]?.lastLinked ?? 0 },
    };
    saveAutoLink(autoLink);
    set({ autoLink });
  },

  markUnlinked: (computerId: string) => {
    autoSession.unlinked.add(computerId);
  },

  autoLinkTick: async () => {
    const byHand = () => get().isLoading || get().isPairingModalOpen;
    const wanted = () =>
      Object.entries(get().autoLink).filter(
        ([id, p]) => p.enabled && !autoSession.unlinked.has(id) && !get().autoLinkBlocked[id]
      );
    if (autoSession.ticking || byHand() || wanted().length === 0) return;
    autoSession.ticking = true;
    const seq = autoSession.manualSeq;
    try {
      const discovered = await kvmGetDiscoveredPeers();
      const trustedPeers = await kvmListTrusted();
      const status = await kvmGetStatus();
      set({ discoveredPeers: discovered, trustedPeers });
      for (const id of autoSession.retry.keys()) {
        if (!discovered.some((d) => d.id === id)) autoSession.retry.delete(id);
      }
      if (byHand() || autoSession.manualSeq !== seq) return;
      if (status.linked_peer || status.connected_peers.length > 0) {
        autoSession.dueAt.clear();
        return;
      }
      const candidates = wanted()
        .filter(([id]) => trustedPeers.some((t) => t.computer_id === id))
        .filter(([id]) => discovered.some((d) => d.id === id))
        .sort(([, a], [, b]) => b.lastLinked - a.lastLinked)
        .map(([id]) => id);
      const id = nextDial(candidates, status.local_id ?? "", Date.now());
      const peer = discovered.find((d) => d.id === id);
      if (!id || !peer) return;

      let finish: (linked: boolean) => void = () => {};
      const done = new Promise<boolean>((resolve) => (finish = resolve));
      autoSession.trying = { id, ip: peer.ip, done };
      let linked = false;
      try {
        linked = await linkPeer(peer, id);
      } catch (e) {
        const message = e instanceof Error ? e.message : String(e);
        if (/not paired|identity changed/i.test(message)) {
          set({ autoLinkBlocked: { ...get().autoLinkBlocked, [id]: message } });
        } else {
          noteFailure(id, Date.now());
        }
        void kvmDebugNote(`AUTO_LINK_FAIL ${message}`).catch(() => {});
      } finally {
        autoSession.trying = null;
        finish(linked);
      }
    } catch {
      // The backend is not ready: the next tick tries again.
    } finally {
      autoSession.ticking = false;
    }
  },

  disconnectPeer: async () => {
    set({ isLoading: true, error: null });
    try {
      const prevPeer = get().selectedPeer;
      // Before the call: a tick during it must already see the Unlink.
      for (const id of [
        get().status.linked_peer?.computer_id,
        prevPeer?.id,
        ...get().topology.computers.filter((c) => !c.is_local).map((c) => c.id),
      ]) {
        if (id) get().markUnlinked(id);
      }
      await kvmDisconnectPeer();
      const currentTopology = get().topology;
      const primary = currentTopology.computers.find((c) => c.is_local) || currentTopology.computers[0];

      const resetTopology: TopologyConfig = prevPeer
        ? {
            computers: currentTopology.computers.filter(
              (c) => c.is_local || c.id !== prevPeer.id
            ),
            links: currentTopology.links.filter(
              (l) => l.from_id !== prevPeer.id && l.to_id !== prevPeer.id
            ),
            remote_origin: null,
          }
        : {
            computers: [primary],
            links: [],
            remote_origin: null,
          };
      if (currentTopology.links.length > 0 || currentTopology.remote_origin) {
        await kvmUpdateTopology(resetTopology).catch(() => {});
      }
      const freshStatus = await kvmGetStatus().catch(() => null);
      set((state) => ({
        status: freshStatus ?? {
          ...state.status,
          linked_peer: null,
          controller_edge: null,
          is_input_trapped: false,
          receiver_entered: false,
          connected_peers: [],
          peers: [],
        },
        selectedPeer: null,
        topology: resetTopology,
        cursorPos: null,
        monitorChangeNotice: null,
        isLoading: false,
      }));
      logActivity({
        kind: "kvm",
        title: prevPeer ? `Unlinked ${prevPeer.name}` : "Unlinked PC",
      });
    } catch (e) {
      set({ error: e instanceof Error ? e.message : String(e), isLoading: false });
    }
  },

  forgetPeer: async (computerId: string) => {
    set({ isLoading: true, error: null });
    try {
      await kvmForgetPeer(computerId);
      forgetLayouts(computerId);
      const { [computerId]: _pref, ...autoLink } = get().autoLink;
      const { [computerId]: _blocked, ...autoLinkBlocked } = get().autoLinkBlocked;
      saveAutoLink(autoLink);
      set({ autoLink, autoLinkBlocked });
      const [freshStatus, trustedPeers] = await Promise.all([
        kvmGetStatus().catch(() => null),
        kvmListTrusted().catch(() => get().trustedPeers),
      ]);
      set((state) => ({
        ...(freshStatus ? { status: freshStatus } : {}),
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
    set({ topology });
    const localNode = topology.computers.find((c) => c.is_local);
    const peerNode = topology.computers.find((c) => !c.is_local);
    if (topology.remote_origin && localNode && peerNode) {
      const seams = computeSeams(
        normalizeMonitors(localNode.monitors, localNode.bounds, "local"),
        normalizeMonitors(peerNode.monitors, peerNode.bounds, "peer"),
        topology.remote_origin
      );
      const side = primarySeamSide(seams, topology.links[0]?.from_edge ?? loadSavedPlacement());
      savePlacement(side);
      const { status } = get();
      const peerId = status.linked_peer?.role === "main" ? status.linked_peer.computer_id : null;
      if (opts?.userChoice && peerId === peerNode.id) {
        saveLayout(
          peerId,
          status.monitors ?? [],
          status.peers?.find((p) => p.id === peerId)?.monitors ?? [],
          topology.remote_origin,
          side
        );
      }
    } else if (topology.links[0]?.from_edge) {
      savePlacement(topology.links[0].from_edge);
    }
    if (opts?.userChoice) set({ error: null });
    try {
      await kvmUpdateTopology(topology);
      const status = await kvmGetStatus().catch(() => null);
      if (status) {
        set({ status });
      }
    } catch (e) {
      set({ error: e instanceof Error ? e.message : String(e) });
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

  openPairingModal: (peer?: DiscoveredPeer) =>
    set({ isPairingModalOpen: true, selectedPeer: peer ?? null }),

  closePairingModal: () =>
    set({ isPairingModalOpen: false }),

  setError: (err) => set({ error: err }),

  updateSettings: (partial) => {
    const prev = get().settings;
    const next = { ...prev, ...partial };
    set({ settings: next });
    saveSettings(next);

    if (
      partial.syncClipboardText !== undefined ||
      partial.syncClipboardImage !== undefined
    ) {
      // The file gate is retired (SPEC-28 §9.3): always sent as true.
      void kvmSetSyncSettings(
        next.syncClipboardText,
        next.syncClipboardImage,
        true
      ).catch(() => {});
    }

    if (partial.debugLog !== undefined) {
      void kvmSetDebugLog(Boolean(next.debugLog)).catch(() => {});
    }

    if (
      partial.continuityDragDropExperimental !== undefined ||
      partial.continuityFileClipboard !== undefined ||
      partial.continuityStagingLimitMb !== undefined ||
      partial.continuityPointerScheme !== undefined ||
      partial.continuityClipPrefetchLimitMb !== undefined
    ) {
      void kvmSetFilesSettings(
        next.continuityDragDropExperimental,
        next.continuityFileClipboard,
        next.continuityStagingLimitMb,
        next.continuityPointerScheme,
        next.continuityClipPrefetchLimitMb
      ).catch(() => {});
    }

    if (
      partial.continuityAudioBridge !== undefined ||
      partial.continuityAudioVolume !== undefined ||
      partial.continuityMediaKeysFollowAudio !== undefined ||
      partial.continuityMuteLinkedWhileBridging !== undefined
    ) {
      void kvmSetAudioSettings(
        next.continuityAudioBridge,
        next.continuityAudioVolume,
        next.continuityMediaKeysFollowAudio,
        next.continuityMuteLinkedWhileBridging
      ).catch(() => {});
    }

    if (
      partial.continuityLockTogether !== undefined ||
      partial.continuitySleepTogether !== undefined ||
      partial.continuityOpenOnLinkedMenu !== undefined
    ) {
      void kvmSetSessionSettings(
        next.continuityLockTogether,
        next.continuitySleepTogether,
        next.continuityOpenOnLinkedMenu
      ).catch(() => {});
    }

    const currentTopology = get().topology;
    const linkSettingsChanged =
      next.cornerDeadzonePx !== prev.cornerDeadzonePx ||
      next.edgeResistanceMs !== prev.edgeResistanceMs;
    if (linkSettingsChanged && currentTopology.links.length > 0) {
      const updatedLinks = currentTopology.links.map((link) => ({
        ...link,
        deadzone_px: next.cornerDeadzonePx,
        resistance_ms: next.edgeResistanceMs,
      }));
      void get().setTopology({ ...currentTopology, links: updatedLinks });
    }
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
    autoSession.reset();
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
      autoLink: loadAutoLink(),
      autoLinkBlocked: {},
    });
  },
  };
});
