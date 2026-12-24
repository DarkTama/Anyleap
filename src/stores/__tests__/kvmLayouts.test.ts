import { describe, it, expect, beforeEach, vi } from "vitest";
import { useKvmStore } from "../kvmStore";
import * as kvmService from "@/services/kvmService";
import type { KvmStatus, MonitorDisplay, TopologyConfig } from "@/types/kvm";

const mon = (name: string, x = 0, width = 1920): MonitorDisplay => ({
  id: name,
  device_name: name,
  x,
  y: 0,
  width,
  height: 1080,
  is_primary: x === 0,
});

const oneMain = [mon("A")];
const twoMain = [mon("A"), mon("B", 1920)];

function status(peerId = "peer-real", main = oneMain, peer = [mon("A")]): KvmStatus {
  return {
    is_host_running: false,
    port: 4177,
    security_pin: "",
    connected_peers: [],
    is_input_trapped: false,
    local_id: "main-pc",
    local_name: "Main",
    monitors: main,
    linked_peer: { computer_id: peerId, name: "Other", role: "main" },
    peers: [
      {
        id: peerId,
        name: "Other",
        is_local: false,
        address: "10.0.0.2",
        bounds: { x: 0, y: 0, width: 1920, height: 1080 },
        monitors: peer,
      },
    ],
  };
}

const PEER = { id: "peer-real", name: "Other", ip: "10.0.0.2", port: 4177 };
const CHOSEN = { x: 200, y: 1080 };
const PRESET = { x: 1920, y: 0 };

const push = () => vi.mocked(kvmService.kvmUpdateTopology);
const lastOrigin = () => push().mock.calls[push().mock.calls.length - 1][0].remote_origin;
const store = () => useKvmStore.getState();
const setStatus = (s: KvmStatus) => vi.mocked(kvmService.kvmGetStatus).mockResolvedValue(s);
const saved = () => localStorage.getItem("anyleap_kvm_layouts");

function placedAt(origin: { x: number; y: number }): TopologyConfig {
  const t = store().topology;
  return { ...t, remote_origin: origin, links: [{ ...t.links[0], from_edge: "bottom", to_edge: "top" }] };
}

/** Restart: in-memory state is gone, stored data stays. */
const restart = () => store().reset();

async function linkAndDrag(s = status(), peer = PEER) {
  setStatus(s);
  await store().connectPeer(peer);
  await store().setTopology(placedAt(CHOSEN), { userChoice: true });
}

describe("saved screen layout", () => {
  beforeEach(() => {
    localStorage.clear();
    store().reset();
    vi.restoreAllMocks();
    vi.spyOn(kvmService, "kvmConnectPeer").mockResolvedValue(undefined);
    vi.spyOn(kvmService, "kvmDisconnectPeer").mockResolvedValue(undefined);
    vi.spyOn(kvmService, "kvmForgetPeer").mockResolvedValue(undefined);
    vi.spyOn(kvmService, "kvmListTrusted").mockResolvedValue([]);
    vi.spyOn(kvmService, "kvmUpdateTopology").mockResolvedValue(undefined);
    vi.spyOn(kvmService, "kvmGetStatus").mockResolvedValue(status());
  });

  it("restores the dragged origin on the next link", async () => {
    await linkAndDrag();
    restart();
    await store().connectPeer(PEER);
    expect(lastOrigin()).toEqual(CHOSEN);
    expect(store().topology.links[0].from_edge).toBe("bottom");
  });

  it("uses the real id for a typed-IP link", async () => {
    await linkAndDrag(status(), { ...PEER, id: "peer-10-0-0-2" });
    restart();
    await store().connectPeer(PEER);
    expect(lastOrigin()).toEqual(CHOSEN);
  });

  it("does not share a layout between two PCs", async () => {
    await linkAndDrag();
    restart();
    setStatus(status("second-pc"));
    await store().connectPeer({ ...PEER, id: "second-pc" });
    expect(lastOrigin()).not.toEqual(CHOSEN);
  });

  it("ignores monitor device names", async () => {
    await linkAndDrag();
    restart();
    setStatus(status("peer-real", [mon("Z")], [mon("Y")]));
    await store().connectPeer(PEER);
    expect(lastOrigin()).toEqual(CHOSEN);
  });

  it("uses the preset and keeps the entry when monitors differ", async () => {
    await linkAndDrag();
    restart();
    const before = saved();
    localStorage.removeItem("anyleap_kvm_placement");
    setStatus(status("peer-real", [mon("A", 0, 2560)]));
    await store().connectPeer(PEER);
    expect(lastOrigin()).toEqual({ x: 2560, y: 0 });
    expect(saved()).toBe(before);
  });

  it("restores without a notice when the old monitors come back during a link", async () => {
    await linkAndDrag();
    setStatus(status("peer-real", twoMain));
    await store().refreshStatus();
    expect(store().monitorChangeNotice).toMatch(/Display layout changed/);
    setStatus(status());
    await store().refreshStatus();
    expect(store().monitorChangeNotice).toBeNull();
    expect(store().topology.remote_origin).toEqual(CHOSEN);
    expect(lastOrigin()).toEqual(CHOSEN);
  });

  it.each([
    ["overlapping", { x: 100, y: 0 }],
    ["seamless", { x: 9000, y: 9000 }],
  ])("falls back to the preset for %s stored data", async (_label, origin) => {
    await linkAndDrag();
    const data = JSON.parse(saved()!);
    Object.assign(data["peer-real"][0], origin);
    localStorage.setItem("anyleap_kvm_layouts", JSON.stringify(data));
    restart();
    localStorage.removeItem("anyleap_kvm_placement");
    await store().connectPeer(PEER);
    expect(lastOrigin()).toEqual(PRESET);
  });

  it("is not written by automatic changes", async () => {
    await store().connectPeer(PEER);
    store().updateSettings({ cornerDeadzonePx: 12 });
    await store().setTopology(placedAt(CHOSEN));
    expect(saved()).toBeNull();
  });

  it("survives a settings change unaltered", async () => {
    await linkAndDrag();
    const before = saved();
    store().updateSettings({ edgeResistanceMs: 200 });
    expect(saved()).toBe(before);
  });

  it("is not saved before the status names the real peer", async () => {
    await store().connectPeer(PEER);
    useKvmStore.setState({ status: { ...status(), linked_peer: null } });
    await store().setTopology(placedAt(CHOSEN), { userChoice: true });
    expect(saved()).toBeNull();
  });

  it("stays after Unlink and goes with Forget", async () => {
    await linkAndDrag();
    await store().disconnectPeer();
    expect(saved()).toContain("peer-real");
    await store().forgetPeer("peer-real");
    expect(saved()).not.toContain("peer-real");
  });

  it("keeps at most 8 per PC, dropping the oldest used", async () => {
    for (let i = 0; i < 9; i++) {
      await linkAndDrag(status("peer-real", [mon("A", 0, 1920 + i * 100)]));
      restart();
    }
    expect(JSON.parse(saved()!)["peer-real"]).toHaveLength(8);
  });

  it.each(["{nope", "[]", '{"peer-real":5}', '{"peer-real":[null,{"main":1}]}'])(
    "ignores broken stored data %s",
    async (raw) => {
      localStorage.setItem("anyleap_kvm_layouts", raw);
      await store().connectPeer(PEER);
      expect(store().error).toBeNull();
      expect(lastOrigin()).toEqual(PRESET);
    }
  );
});
