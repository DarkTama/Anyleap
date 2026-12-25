import { create } from "zustand";

/**
 * The newest latency sample per Companion. Kept apart from the device list: samples come
 * every 5 s, and replacing that list restarts everything that polls adb over it.
 */
export const useCompanionLatency = create<{ byDevice: Record<string, number> }>(() => ({
  byDevice: {},
}));

export interface LinkStatusEvent {
  deviceId: string;
  connected: boolean;
  rttMs: number | null;
}

/** A sample only updates the latency; a connect or disconnect needs a new device list. */
export function applyLinkStatus(
  { deviceId, rttMs }: LinkStatusEvent,
  relist: () => void,
): void {
  useCompanionLatency.setState(({ byDevice }) => {
    const next = { ...byDevice };
    if (rttMs === null) delete next[deviceId];
    else next[deviceId] = rttMs;
    return { byDevice: next };
  });
  if (rttMs === null) relist();
}
