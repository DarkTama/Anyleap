import { describe, it, expect, beforeEach, vi } from "vitest";
import {
  applyContinuityNoticeConditionClear,
  reduceAudioState,
  reduceContinuityNotice,
  reduceTransferProgress,
  removeTransferProgress,
  useKvmStore,
} from "../kvmStore";
import * as kvmService from "@/services/kvmService";
import { resetKvmPrefs } from "../kvmPrefs";
import { useActivityStore } from "../activityStore";
import type { KvmSnapshot, KvmStatus } from "@/types/kvm";

const node = (id: string, is_local: boolean) => ({
  id,
  name: is_local ? "Main (This PC)" : "Laptop",
  is_local,
  bounds: { x: 0, y: 0, width: 1920, height: 1080 },
  monitors: [{ id: "mon-1", x: 0, y: 0, width: 1920, height: 1080, is_primary: true }],
});

const linked: KvmSnapshot = {
  prefs: {
    version: 1,
    settings: { edgeResistanceMs: 250 } as never,
    allowControl: true,
    placement: "top",
    autoLink: { bbb: { enabled: true, lastLinked: 5 } },
    layouts: {},
  },
  topology: {
    computers: [node("main-pc", true), node("peer-1", false)],
    links: [],
    remote_origin: { x: 1920, y: 0 },
  },
  linking: null,
  autoLinkBlocked: {},
  layoutNotice: null,
  saveError: null,
};

function mockRust(snapshot: KvmSnapshot) {
  vi.spyOn(kvmService, "kvmState").mockResolvedValue(snapshot);
  const status: KvmStatus = {
    is_host_running: true,
    port: 4177,
    security_pin: "123456",
    connected_peers: [],
    is_input_trapped: false,
    controller_edge: null,
    linked_peer: null,
    peers: [],
  };
  return vi.spyOn(kvmService, "kvmGetStatus").mockResolvedValue(status);
}

describe("kvmStore", () => {
  beforeEach(() => {
    localStorage.clear();
    resetKvmPrefs();
    useKvmStore.getState().reset();
    vi.restoreAllMocks();
  });

  it("initializes with default status and host offline", () => {
    const state = useKvmStore.getState();
    expect(state.status.is_host_running).toBe(false);
    expect(state.discoveredPeers).toHaveLength(0);
    expect(state.topology.computers).toHaveLength(1);
    expect(state.topology.computers[0].is_local).toBe(true);
  });

  it("handles startServer success", async () => {
    vi.spyOn(kvmService, "kvmStartServer").mockResolvedValue({
      is_host_running: true,
      port: 4177,
      security_pin: "123456",
      connected_peers: [],
      is_input_trapped: false,
    });

    await useKvmStore.getState().startServer();
    const state = useKvmStore.getState();
    expect(state.status.is_host_running).toBe(true);
    expect(state.status.security_pin).toBe("123456");
  });

  it("connectPeer asks Rust to link and shows what Rust holds", async () => {
    const link = vi.spyOn(kvmService, "kvmLink").mockResolvedValue(true);
    mockRust(linked);

    // A typed IP: the real id comes from the answer.
    const typed = { id: "peer-192-168-1-60", name: "PC", ip: "192.168.1.60", port: 4177 };
    await useKvmStore.getState().connectPeer(typed);

    expect(link).toHaveBeenCalledWith(typed);
    const state = useKvmStore.getState();
    expect(state.selectedPeer).toMatchObject({ id: "peer-1", name: "Laptop" });
    expect(state.topology).toEqual(linked.topology);
    expect(state.settings.edgeResistanceMs).toBe(250);
    expect(state.autoLink.bbb.enabled).toBe(true);
    expect(state.placement).toBe("top");
    expect(state.isLoading).toBe(false);
  });

  it("shows the notice and the blocked reasons, and sends a dismissal", async () => {
    mockRust({ ...linked, layoutNotice: "Display layout changed", autoLinkBlocked: { bbb: "why" } });
    const dismiss = vi.spyOn(kvmService, "kvmDismissLayoutNotice").mockResolvedValue(undefined);

    await useKvmStore.getState().refreshStatus();
    expect(useKvmStore.getState().monitorChangeNotice).toBe("Display layout changed");
    expect(useKvmStore.getState().autoLinkBlocked).toEqual({ bbb: "why" });

    useKvmStore.getState().dismissMonitorChangeNotice();
    expect(useKvmStore.getState().monitorChangeNotice).toBeNull();
    expect(dismiss).toHaveBeenCalled();
  });

  it("drops the selected PC once it is gone, but not under the PIN dialog", async () => {
    vi.spyOn(kvmService, "kvmSetPairingOpen").mockResolvedValue(undefined);
    mockRust({ ...linked, topology: { computers: [], links: [], remote_origin: null } });
    const peer = { id: "old", name: "Old", ip: "192.168.1.99", port: 4177 };

    useKvmStore.getState().openPairingModal(peer);
    await useKvmStore.getState().refreshStatus();
    expect(useKvmStore.getState().selectedPeer).toEqual(peer);

    useKvmStore.getState().closePairingModal();
    await useKvmStore.getState().refreshStatus();
    expect(useKvmStore.getState().selectedPeer).toBeNull();
  });

  it("tells Rust while the PIN dialog is open", () => {
    const open = vi.spyOn(kvmService, "kvmSetPairingOpen").mockResolvedValue(undefined);
    useKvmStore.getState().openPairingModal();
    useKvmStore.getState().closePairingModal();
    expect(open.mock.calls).toEqual([[true], [false]]);
  });

  it("shows a failed save once", async () => {
    mockRust({ ...linked, saveError: "disk full" });
    await useKvmStore.getState().refreshStatus();
    expect(useKvmStore.getState().error).toBe("disk full");
    useKvmStore.getState().setError(null);
    await useKvmStore.getState().refreshStatus();
    expect(useKvmStore.getState().error).toBeNull();
  });

  it("disconnectPeer (Unlink) refreshes status from backend (H3)", async () => {
    const unlink = vi.spyOn(kvmService, "kvmUnlink").mockResolvedValue(undefined);
    const getStatusSpy = mockRust({ ...linked, topology: { computers: [], links: [] } });

    useKvmStore.setState({ topology: linked.topology });
    await useKvmStore.getState().disconnectPeer();
    expect(useActivityStore.getState().activities[0].title).toBe("Unlinked Laptop");
    expect(unlink).toHaveBeenCalled();
    expect(getStatusSpy).toHaveBeenCalled();
    expect(useKvmStore.getState().status.linked_peer).toBeNull();
    expect(useKvmStore.getState().status.controller_edge).toBeNull();
  });

  it("setTopology sends the layout to Rust with who chose it", async () => {
    const send = vi.spyOn(kvmService, "kvmSetLayout").mockResolvedValue(undefined);
    mockRust(linked);
    await useKvmStore.getState().setTopology(linked.topology, { userChoice: true });
    expect(send).toHaveBeenCalledWith(linked.topology, true);
  });

  it("reduces transfer progress, continuity notices, and audio state", () => {
    let transfers = reduceTransferProgress([], {
      id: "t1",
      kind: "drag",
      name: "notes.txt",
      pct: 25,
    });
    transfers = reduceTransferProgress(transfers, {
      id: "t2",
      kind: "clip",
      name: "photo.png",
      pct: 120,
    });
    transfers = reduceTransferProgress(transfers, {
      id: "t1",
      kind: "drag",
      name: "notes.txt",
      pct: -5,
    });
    expect(transfers).toEqual([
      { id: "t1", kind: "drag", name: "notes.txt", pct: 0 },
      { id: "t2", kind: "clip", name: "photo.png", pct: 100 },
    ]);
    expect(removeTransferProgress(transfers, "t1")).toEqual([
      { id: "t2", kind: "clip", name: "photo.png", pct: 100 },
    ]);

    expect(reduceContinuityNotice(null, { text: "   " }, 100)).toBeNull();
    expect(reduceContinuityNotice(null, { text: "  Saved to Downloads  " }, 1234)).toEqual({
      id: "notice-1234",
      text: "Saved to Downloads",
      timestamp: 1234,
    });

    expect(
      reduceAudioState(
        { streaming: false, level: 0, linkedMute: "unknown" },
        { streaming: true, level: 1.5, linkedMute: "unsupported" }
      )
    ).toEqual({ streaming: true, level: 1, linkedMute: "unsupported" });

    expect(
      reduceTransferProgress([], {
        id: "offer-1",
        kind: "clip",
        name: "archive.7z",
        pct: 50,
        state: "awaiting_fetch",
        sizeBytes: 204800,
      })
    ).toEqual([
      {
        id: "offer-1",
        kind: "clip",
        name: "archive.7z",
        pct: 0,
        state: "awaiting_fetch",
        sizeBytes: 204800,
      },
    ]);
  });

  it("holds conditional secure notices for at least 6s or until cleared", () => {
    const notice = reduceContinuityNotice(
      null,
      {
        text: "Secure screen — phone screen turned on",
        minDurationMs: 6000,
        condition: { serial: "DEV1", kind: "secure" },
      },
      1000,
    );
    expect(notice).toMatchObject({
      text: "Secure screen — phone screen turned on",
      minDurationMs: 6000,
      expiresAt: 7000,
      condition: { serial: "DEV1", kind: "secure" },
      conditionCleared: false,
    });

    // Cleared before 6s -> remains with conditionCleared: true until 7000
    const clearedEarly = applyContinuityNoticeConditionClear(
      notice,
      (c) => c.serial === "DEV1",
      3000,
    );
    expect(clearedEarly?.conditionCleared).toBe(true);

    // Cleared after 6s -> dismissed immediately
    const clearedLate = applyContinuityNoticeConditionClear(
      notice,
      (c) => c.serial === "DEV1",
      7000,
    );
    expect(clearedLate).toBeNull();
  });
});
