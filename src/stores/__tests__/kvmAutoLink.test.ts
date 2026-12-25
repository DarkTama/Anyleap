import { describe, it, expect, beforeEach, afterEach, vi } from "vitest";
import { useKvmStore } from "../kvmStore";
import * as kvmService from "@/services/kvmService";
import type { DiscoveredPeer, KvmStatus } from "@/types/kvm";

const beacon = (id: string, ip = "10.0.0.2"): DiscoveredPeer => ({ id, name: id, ip, port: 4177 });

let myId = "aaa";
let linked: { computer_id: string; role: "main" | "linked" } | null = null;
let controllers: string[] = [];
let discovered: DiscoveredPeer[] = [];
let trusted: string[] = [];

function status(): KvmStatus {
  return {
    is_host_running: false,
    port: 4177,
    security_pin: "",
    connected_peers: controllers,
    is_input_trapped: false,
    local_id: myId,
    local_name: "Main",
    linked_peer: linked && { ...linked, name: linked.computer_id },
  };
}

const store = () => useKvmStore.getState();
const connect = () => vi.mocked(kvmService.kvmConnectPeer);
const dialled = () => connect().mock.calls.map((c) => c[2]);
const tick = () => store().autoLinkTick();
const after = async (ms: number) => {
  vi.advanceTimersByTime(ms);
  await tick();
};

/** Dialling succeeds: the backend then reports that PC as linked. */
const answer = async (_ip: string, _port?: number, expectedId?: string) => {
  linked = { computer_id: expectedId ?? "bbb", role: "main" };
};

function enable(...ids: string[]) {
  for (const id of ids) store().setAutoLink(id, true);
}

describe("automatic link", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    localStorage.clear();
    vi.restoreAllMocks();
    myId = "aaa";
    linked = null;
    controllers = [];
    discovered = [beacon("bbb")];
    trusted = ["bbb"];
    vi.spyOn(kvmService, "kvmConnectPeer").mockImplementation(answer);
    vi.spyOn(kvmService, "kvmDisconnectPeer").mockImplementation(async () => {
      linked = null;
    });
    vi.spyOn(kvmService, "kvmForgetPeer").mockResolvedValue(undefined);
    vi.spyOn(kvmService, "kvmUpdateTopology").mockResolvedValue(undefined);
    vi.spyOn(kvmService, "kvmDebugNote").mockResolvedValue(undefined);
    vi.spyOn(kvmService, "kvmGetStatus").mockImplementation(async () => status());
    vi.spyOn(kvmService, "kvmGetDiscoveredPeers").mockImplementation(async () => discovered);
    vi.spyOn(kvmService, "kvmListTrusted").mockImplementation(async () =>
      trusted.map((id) => ({ computer_id: id, name: id, address: "10.0.0.2" }))
    );
    store().reset();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("is off by default", async () => {
    await tick();
    expect(connect()).not.toHaveBeenCalled();
  });

  it("does not dial a PC switched off again", async () => {
    enable("bbb");
    store().setAutoLink("bbb", false);
    await tick();
    expect(connect()).not.toHaveBeenCalled();
  });

  it("does not dial an id that is not paired", async () => {
    enable("bbb");
    trusted = [];
    await tick();
    expect(connect()).not.toHaveBeenCalled();
  });

  it.each(["main", "linked"] as const)("does not dial while linked as %s", async (role) => {
    enable("bbb");
    linked = { computer_id: "ccc", role };
    await tick();
    expect(connect()).not.toHaveBeenCalled();
  });

  it("does not dial while another PC is connected to this one", async () => {
    enable("bbb");
    controllers = ["Someone"];
    await tick();
    expect(connect()).not.toHaveBeenCalled();
  });

  it("does not dial while a link is being made by hand", async () => {
    enable("bbb");
    useKvmStore.setState({ isPairingModalOpen: true });
    await tick();
    expect(connect()).not.toHaveBeenCalled();
  });

  it("dials the beacon address and opens nothing", async () => {
    enable("bbb");
    await tick();
    expect(connect()).toHaveBeenCalledWith("10.0.0.2", 4177, "bbb");
    expect(store().isPairingModalOpen).toBe(false);
    expect(store().isLoading).toBe(false);
    expect(store().topology.computers[1].id).toBe("bbb");
  });

  it("survives a restart and picks the PC linked most recently", async () => {
    discovered = [beacon("bbb"), beacon("ccc", "10.0.0.3")];
    trusted = ["bbb", "ccc"];
    await store().connectPeer(beacon("bbb"));
    vi.advanceTimersByTime(1000);
    linked = null;
    connect().mockImplementation(async () => {
      linked = { computer_id: "ccc", role: "main" };
    });
    await store().connectPeer(beacon("ccc", "10.0.0.3"));
    linked = null;
    connect().mockClear().mockImplementation(answer);
    enable("bbb", "ccc");
    store().reset();
    await tick();
    expect(dialled()).toEqual(["ccc"]);
  });

  it("waits 5 s more when its own id is the greater one", async () => {
    myId = "zzz";
    enable("bbb");
    await tick();
    await after(4000);
    expect(connect()).not.toHaveBeenCalled();
    await after(1000);
    expect(dialled()).toEqual(["bbb"]);
  });

  it("checks again after the wait", async () => {
    myId = "zzz";
    enable("bbb");
    await tick();
    controllers = ["bbb"];
    await after(5000);
    expect(connect()).not.toHaveBeenCalled();
  });

  it("backs off from 5 s to 60 s, silently, and starts again after the PC was gone", async () => {
    enable("bbb");
    connect().mockRejectedValue(new Error("Connection timed out"));
    await tick();
    let tries = 1;
    for (const wait of [5, 10, 20, 40, 60, 60]) {
      await after(wait * 1000 - 1);
      expect(connect()).toHaveBeenCalledTimes(tries);
      await after(1);
      expect(connect()).toHaveBeenCalledTimes(++tries);
    }
    expect(store().error).toBeNull();
    discovered = [];
    await after(2000);
    discovered = [beacon("bbb")];
    await after(2000);
    expect(connect()).toHaveBeenCalledTimes(tries + 1);
  });

  it.each(["Peer not paired — enter its PIN first", "Peer identity changed — re-pair"])(
    "stops after '%s' until a link by hand works",
    async (message) => {
      enable("bbb");
      connect().mockRejectedValue(new Error(message));
      await tick();
      await after(600_000);
      expect(connect()).toHaveBeenCalledTimes(1);
      expect(store().autoLinkBlocked.bbb).toBe(message);
      expect(store().error).toBeNull();

      connect().mockImplementation(answer);
      await store().connectPeer(beacon("bbb"));
      expect(store().autoLinkBlocked.bbb).toBeUndefined();
      linked = null;
      await after(2000);
      expect(connect()).toHaveBeenCalledTimes(3);
    }
  );

  it("stays unlinked after Unlink here, until Link is clicked", async () => {
    enable("bbb");
    await tick();
    await store().disconnectPeer();
    await after(600_000);
    expect(connect()).toHaveBeenCalledTimes(1);

    await store().connectPeer(beacon("bbb"));
    linked = null;
    await after(2000);
    expect(connect()).toHaveBeenCalledTimes(3);
  });

  it("stays unlinked after an Unlink by the other PC", async () => {
    enable("bbb");
    await tick();
    store().markUnlinked("bbb");
    linked = null;
    await after(600_000);
    expect(connect()).toHaveBeenCalledTimes(1);
  });

  it("links again when the link just breaks", async () => {
    enable("bbb");
    await tick();
    linked = null;
    await after(2000);
    expect(connect()).toHaveBeenCalledTimes(2);
  });

  it("lets a link by hand to another PC win over a try under way", async () => {
    enable("bbb");
    let release = () => {};
    connect().mockImplementationOnce(() => new Promise<void>((r) => (release = r)));
    const trying = tick();
    await vi.advanceTimersByTimeAsync(0);
    connect().mockImplementation(async () => {
      linked = { computer_id: "ccc", role: "main" };
    });
    await store().connectPeer(beacon("ccc", "10.0.0.3"));
    release();
    await trying;
    expect(store().topology.computers[1].id).toBe("ccc");
    expect(kvmService.kvmUpdateTopology).toHaveBeenCalledTimes(1);
  });

  it("does not dial twice when Link is clicked for the PC being tried", async () => {
    enable("bbb");
    let release = () => {};
    connect().mockImplementationOnce(
      () =>
        new Promise<void>((r) => {
          release = () => {
            linked = { computer_id: "bbb", role: "main" };
            r();
          };
        })
    );
    const trying = tick();
    await vi.advanceTimersByTimeAsync(0);
    const byHand = store().connectPeer(beacon("bbb"));
    release();
    await Promise.all([trying, byHand]);
    expect(connect()).toHaveBeenCalledTimes(1);
    expect(store().topology.computers[1].id).toBe("bbb");
    expect(store().isLoading).toBe(false);
  });

  it("shows no error and changes nothing when the answer is from another PC", async () => {
    enable("bbb");
    connect().mockRejectedValue(new Error("Automatic link refused: wrong peer"));
    await tick();
    expect(kvmService.kvmUpdateTopology).not.toHaveBeenCalled();
    expect(store().error).toBeNull();
  });

  it("is cleared by Forget", async () => {
    enable("bbb");
    await store().forgetPeer("bbb");
    expect(store().autoLink.bbb).toBeUndefined();
    expect(localStorage.getItem("anyleap_kvm_auto_link")).not.toContain("bbb");
  });
});
