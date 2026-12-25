import { describe, it, expect, beforeEach, vi } from "vitest";
import { useAppUpdateStore } from "../appUpdateStore";

const calls: string[] = [];
vi.mock("@tauri-apps/plugin-updater", () => ({
  check: async () => ({
    download: async () => void calls.push("download"),
    install: async () => void calls.push("install"),
  }),
}));
vi.mock("@/lib/tauri", () => ({
  showOnNextStart: async () => void calls.push("show-next-start"),
}));

describe("appUpdateStore", () => {
  beforeEach(() => {
    useAppUpdateStore.getState().reset();
    vi.restoreAllMocks();
  });

  it("starts in idle state", () => {
    const state = useAppUpdateStore.getState();
    expect(state.phase).toBe("idle");
    expect(state.progress).toBeNull();
    expect(state.error).toBeNull();
    expect(state.hasUpdate).toBe(false);
  });

  it("resets state properly", () => {
    useAppUpdateStore.setState({ phase: "error", error: "Download failed", hasUpdate: true });
    useAppUpdateStore.getState().reset();
    const state = useAppUpdateStore.getState();
    expect(state.phase).toBe("idle");
    expect(state.error).toBeNull();
    expect(state.hasUpdate).toBe(false);
  });

  it("asks for a visible window just before the installer restarts the app", async () => {
    await useAppUpdateStore.getState().installUpdate();
    expect(calls).toEqual(["download", "show-next-start", "install"]);
    expect(useAppUpdateStore.getState().phase).toBe("ready");
  });

  it("updates state on manual dismiss", () => {
    useAppUpdateStore.setState({ hasUpdate: true, availableVersion: "0.9.7" });
    useAppUpdateStore.getState().dismissUpdate();
    expect(useAppUpdateStore.getState().dismissed).toBe(true);
  });
});
