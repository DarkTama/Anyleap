import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { create } from "zustand";
import { loadActivities } from "@/lib/persist";

export type ActivityKind =
  | "mirror"
  | "camera"
  | "screenshot"
  | "files"
  | "clipboard"
  | "app"
  | "kvm"
  | "device";

export interface Activity {
  id: string;
  kind: ActivityKind;
  title: string;
  detail?: string;
  deviceId?: string;
  at: number;
  durationMs?: number;
}

export const MAX_ACTIVITIES = 200;

interface ActivityStore {
  activities: Activity[];
  loaded: boolean;
  load: () => Promise<void>;
  clear: () => Promise<void>;
}

// SPEC-38: Rust is the only writer of the log. A window sends its entries there and adds to
// its list what Rust says was written.
let listening: Promise<unknown> | null = null;

function listenForEntries(): Promise<unknown> {
  listening ??= Promise.all([
    listen<Activity>("activity-added", ({ payload }) => {
      const { activities } = useActivityStore.getState();
      if (activities.some((a) => a.id === payload.id)) return;
      useActivityStore.setState({
        activities: [payload, ...activities].slice(0, MAX_ACTIVITIES),
      });
    }),
    listen("activity-cleared", () => useActivityStore.setState({ activities: [] })),
  ]);
  return listening;
}

export const useActivityStore = create<ActivityStore>((set, get) => ({
  activities: [],
  loaded: false,

  load: async () => {
    try {
      // Before the read, so that nothing written during it is missed.
      await listenForEntries();
      const persisted = await loadActivities<Activity>();
      const current = get().activities;
      // Merge any entries that arrived before hydration completed, newest first.
      const byId = new Map<string, Activity>();
      for (const item of persisted) {
        if (item && typeof item.id === "string" && typeof item.at === "number") {
          byId.set(item.id, item);
        }
      }
      for (const item of current) {
        byId.set(item.id, item);
      }
      const merged = Array.from(byId.values())
        .sort((a, b) => b.at - a.at)
        .slice(0, MAX_ACTIVITIES);
      set({ activities: merged, loaded: true });
    } catch {
      set({ loaded: true });
    }
  },

  clear: async () => {
    await invoke("activity_clear").catch(() => {});
  },
}));

/** Single public entry point for recording an activity in the timeline. */
export function logActivity(a: Omit<Activity, "id" | "at">): void {
  void invoke("activity_add", { activity: a })?.catch(() => {});
}

export function formatRelativeTime(at: number, now = Date.now()): string {
  const diffSec = Math.max(0, Math.floor((now - at) / 1000));
  if (diffSec < 60) return "just now";
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) return `${diffMin} m ago`;
  const diffHr = Math.floor(diffMin / 60);
  if (diffHr < 24) return `${diffHr} h ago`;
  const diffDay = Math.floor(diffHr / 24);
  return `${diffDay} d ago`;
}

export function formatDuration(durationMs: number): string {
  const totalSec = Math.max(0, Math.round(durationMs / 1000));
  if (totalSec < 60) return `${totalSec} s`;
  const min = Math.round(totalSec / 60);
  if (min < 60) return `${min} min`;
  const hr = Math.floor(min / 60);
  const remMin = min % 60;
  return remMin > 0 ? `${hr} h ${remMin} m` : `${hr} h`;
}
