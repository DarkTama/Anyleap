import { describe, it, expect, beforeEach, vi } from "vitest";
import { useKvmStore } from "../kvmStore";
import * as kvmService from "@/services/kvmService";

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
    store().reset();
    vi.restoreAllMocks();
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

describe("settings and the screen layout", () => {
  beforeEach(() => {
    localStorage.clear();
    store().reset();
    vi.restoreAllMocks();
  });

  it("is pushed again only for a changed deadzone or dwell", () => {
    const push = vi.spyOn(kvmService, "kvmUpdateTopology").mockResolvedValue(undefined);
    vi.spyOn(kvmService, "kvmSetAudioSettings").mockResolvedValue(undefined as never);
    useKvmStore.setState({
      topology: {
        computers: [],
        links: [
          {
            from_id: "a",
            from_edge: "right",
            to_id: "b",
            to_edge: "left",
            offset_x: 0,
            offset_y: 0,
            deadzone_px: store().settings.cornerDeadzonePx,
            resistance_ms: store().settings.edgeResistanceMs,
          },
        ],
        remote_origin: null,
      },
    });
    store().updateSettings({ continuityAudioVolume: 40 });
    store().updateSettings({ cornerDeadzonePx: store().settings.cornerDeadzonePx });
    expect(push).not.toHaveBeenCalled();
    store().updateSettings({ edgeResistanceMs: store().settings.edgeResistanceMs + 50 });
    expect(push).toHaveBeenCalledTimes(1);
  });
});
