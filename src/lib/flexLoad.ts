import type { FlexLoadSample } from "./types";

export const LOAD_CLOSED_INTERVAL_MS = 15_000;
export const LOAD_OPEN_CPU_INTERVAL_MS = 3_000;
export const LOAD_OPEN_MEM_INTERVAL_MS = 15_000;
export const DASH = "–";

export function formatCpuPercent(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return DASH;
  if (value > 0 && value < 1) return "<1%";
  return `${Math.round(value)}%`;
}

export function formatMemoryMb(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return DASH;
  if (value >= 1000) return `${(value / 1024).toFixed(1)} GB`;
  return `${Math.round(value)} MB`;
}

export function formatBatteryLine(
  level: number | null | undefined,
  currentMa: number | null | undefined,
  status?: string | null,
): string {
  if (level === null || level === undefined) return DASH;
  if (status === "charging") {
    return `${level}%, charging`;
  }
  if (status === "discharging") {
    const known = currentMa !== null && currentMa !== undefined && Number.isFinite(currentMa);
    return `${level}%, using ${known ? Math.round(Math.abs(currentMa)) : DASH} mA`;
  }
  return `${level}%`;
}

export function formatTemperatureLine(
  tempC: number | null | undefined,
  thermalStatus: string | null | undefined,
): string {
  if (tempC === null || tempC === undefined || !Number.isFinite(tempC)) return DASH;
  const deg = `${Math.round(tempC)} °C`;
  return thermalStatus ? `${deg}, ${thermalStatus}` : deg;
}

export function flexCombinedCpu(sample: FlexLoadSample | null): number | null {
  if (!sample) return null;
  if (sample.cpuAppsPercent === null || sample.cpuAnyleapPercent === null) return null;
  return sample.cpuAppsPercent + sample.cpuAnyleapPercent;
}

export function flexCombinedMem(sample: FlexLoadSample | null): number | null {
  if (!sample) return null;
  if (sample.memAppsMb === null || sample.memAnyleapMb === null) return null;
  return sample.memAppsMb + sample.memAnyleapMb;
}

export interface LoadPollSnapshot {
  panelOpen: boolean;
  hidden: boolean;
  minimized: boolean;
}

export function nextLoadIntervalMs(panelOpen: boolean): number {
  return panelOpen ? LOAD_OPEN_CPU_INTERVAL_MS : LOAD_CLOSED_INTERVAL_MS;
}

export function shouldRunLoadSample(snap: LoadPollSnapshot): boolean {
  return !snap.hidden && !snap.minimized;
}

export interface LoadPollerDeps {
  getSnapshot: () => LoadPollSnapshot;
  /** `null` = the phone is locked, asleep or unknown, and nothing was read on it. */
  readLoad: (includeMemory: boolean) => Promise<FlexLoadSample | null>;
  onSample: (sample: FlexLoadSample) => void;
  now?: () => number;
}

/**
 * Coordinates SPEC-47 §3 phone load polling:
 * - Closed: every 15 s (CPU + memory)
 * - Open: CPU every 3 s, memory every 15 s
 * - Hidden or minimised: none. Locked: the backend reads nothing, and is asked
 *   again every 3 s so that the reading starts by itself after an unlock
 * - Strictly one reading in flight at a time
 */
export function createLoadPoller(deps: LoadPollerDeps) {
  const now = deps.now ?? (() => Date.now());
  let inFlight = false;
  let paused = false;
  let lastMemAt = -Infinity;

  const tick = async (forceMemory = false): Promise<boolean> => {
    if (inFlight) return false;
    const snap = deps.getSnapshot();
    if (!shouldRunLoadSample(snap)) return false;

    inFlight = true;
    try {
      const wantMemory =
        forceMemory || !snap.panelOpen || now() - lastMemAt >= LOAD_OPEN_MEM_INTERVAL_MS;
      // A failed read is not a pause: it waits its usual turn.
      const sample = await deps.readLoad(wantMemory).catch(() => undefined);
      paused = sample === null;
      if (paused) lastMemAt = -Infinity;
      if (!sample) return false;
      if (wantMemory) lastMemAt = now();
      deps.onSample(sample);
      return true;
    } finally {
      inFlight = false;
    }
  };

  return {
    tick,
    /** How long to wait before the next tick. */
    delayMs: () =>
      paused ? LOAD_OPEN_CPU_INTERVAL_MS : nextLoadIntervalMs(deps.getSnapshot().panelOpen),
  };
}
