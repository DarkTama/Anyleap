import { describe, it, expect, beforeEach, vi } from "vitest";
import { useKvmStore } from "../kvmStore";
import * as kvmService from "@/services/kvmService";
import { resetKvmPrefs } from "../kvmPrefs";

const status = {
  is_host_running: false,
  port: 4177,
  security_pin: "",
  connected_peers: [],
  is_input_trapped: false,
  local_id: "main-pc",
  local_name: "Main",
  monitors: [],
  peers: [],
};

const store = () => useKvmStore.getState();

describe("KVM error message", () => {
  beforeEach(() => {
    localStorage.clear();
    resetKvmPrefs();
    store().reset();
    vi.restoreAllMocks();
    vi.spyOn(kvmService, "kvmState").mockResolvedValue({
      prefs: null,
      topology: { computers: [], links: [] },
      linking: null,
      autoLinkBlocked: {},
      layoutNotice: null,
      saveError: null,
    });
  });

  it("stays across the status poll and goes with the next user action", async () => {
    vi.spyOn(kvmService, "kvmGetStatus").mockResolvedValue(status);
    vi.spyOn(kvmService, "kvmSendFile").mockResolvedValue(undefined);
    store().setError("Link failed: not reachable");
    await store().refreshStatus();
    expect(store().error).toBe("Link failed: not reachable");
    await store().sendFile("C:/a.txt");
    expect(store().error).toBeNull();
  });

  it("of a failed poll goes with the next good one", async () => {
    const poll = vi.spyOn(kvmService, "kvmGetStatus").mockRejectedValueOnce(new Error("busy"));
    await store().refreshStatus();
    expect(store().error).toBe("busy");
    poll.mockResolvedValue(status);
    await store().refreshStatus();
    expect(store().error).toBeNull();
  });
});
