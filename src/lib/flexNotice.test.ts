import { describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { startMirror } from "./tauri";
import { useAppStore } from "@/store/useAppStore";
import type { CoreSettings } from "./types";

const emit = vi.fn((..._args: unknown[]) => Promise.resolve());
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(() => Promise.resolve({})) }));
vi.mock("@tauri-apps/api/event", () => ({
  emit: (...args: unknown[]) => emit(...args),
  listen: vi.fn(() => Promise.resolve(() => {})),
}));
vi.mock("./settingsStore", () => ({ getSharedStore: () => Promise.resolve({}) }));
vi.mock("./flexWarning", () => ({
  takeFlexSecureWarning: () => Promise.resolve(true),
  FLEX_SECURE_WARNING_TEXT: "warning",
}));

describe("the first Flex session", () => {
  it("sends the warning as a continuity notice of 8 s", async () => {
    await startMirror("DEV1", { flexDisplay: true } as CoreSettings);
    await vi.waitFor(() =>
      expect(emit).toHaveBeenCalledWith("kvm-continuity-notice", {
        text: "warning",
        minDurationMs: 8000,
      }),
    );
  });
});

describe("a start", () => {
  it("tells Rust which preset the session window is for", async () => {
    useAppStore.setState({ currentMode: "mirror" });
    await startMirror("DEV1", {} as CoreSettings);
    expect(invoke).toHaveBeenLastCalledWith("start_mirror", expect.objectContaining({ preset: "mirror" }));
  });
});
