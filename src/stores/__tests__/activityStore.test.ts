import { describe, it, expect, beforeEach, vi } from "vitest";

const mockStorage = new Map<string, unknown>();
const events = new Map<string, (event: { payload: unknown }) => void>();

vi.mock("@/lib/persist", () => ({
  loadActivities: vi.fn(async () => structuredClone(mockStorage.get("activities") ?? [])),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(async () => {}) }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
    events.set(name, handler);
    return () => {};
  }),
}));

import { invoke } from "@tauri-apps/api/core";
import {
  logActivity,
  MAX_ACTIVITIES,
  useActivityStore,
  formatRelativeTime,
  formatDuration,
  type Activity,
} from "../activityStore";

const entry = (id: string, at: number): Activity => ({ id, kind: "device", title: id, at });
const added = (a: Activity) => events.get("activity-added")!({ payload: a });
const ids = () => useActivityStore.getState().activities.map((a) => a.id);

describe("activityStore", () => {
  beforeEach(() => {
    mockStorage.clear();
    vi.mocked(invoke).mockClear();
    useActivityStore.setState({ activities: [], loaded: false });
  });

  it("sends an entry to Rust and keeps no list of its own, so a window that never loaded the log cannot replace it", () => {
    logActivity({ kind: "screenshot", title: "Screenshot taken" });
    expect(invoke).toHaveBeenCalledWith("activity_add", {
      activity: { kind: "screenshot", title: "Screenshot taken" },
    });
    expect(ids()).toEqual([]);
  });

  it("reads the stored entries once and adds what Rust wrote, newest first, each once", async () => {
    mockStorage.set("activities", [entry("old", 1)]);
    await useActivityStore.getState().load();
    added(entry("new", 2));
    added(entry("new", 2));
    expect(ids()).toEqual(["new", "old"]);
    await useActivityStore.getState().load();
    expect(ids()).toEqual(["new", "old"]);
  });

  it("caps the list at 200", async () => {
    await useActivityStore.getState().load();
    for (let i = 0; i < MAX_ACTIVITIES + 15; i++) added(entry(`e${i}`, i));
    expect(ids()).toHaveLength(MAX_ACTIVITIES);
    expect(ids()[0]).toBe(`e${MAX_ACTIVITIES + 14}`);
  });

  it("asks Rust to clear and empties the list when Rust says so", async () => {
    await useActivityStore.getState().load();
    added(entry("a", 1));
    await useActivityStore.getState().clear();
    expect(invoke).toHaveBeenCalledWith("activity_clear");
    events.get("activity-cleared")!({ payload: null });
    expect(ids()).toEqual([]);
  });

  it("formats relative time and duration", () => {
    const now = 1_700_000_000_000;
    expect(formatRelativeTime(now - 10_000, now)).toBe("just now");
    expect(formatRelativeTime(now - 120_000, now)).toBe("2 m ago");
    expect(formatRelativeTime(now - 7_200_000, now)).toBe("2 h ago");
    expect(formatDuration(45_000)).toBe("45 s");
    expect(formatDuration(720_000)).toBe("12 min");
  });
});
