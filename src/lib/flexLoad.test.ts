import { describe, expect, it, vi } from "vitest";
import {
  LOAD_CLOSED_INTERVAL_MS,
  LOAD_OPEN_CPU_INTERVAL_MS,
  LOAD_OPEN_MEM_INTERVAL_MS,
  createLoadPoller,
  flexCombinedCpu,
  flexCombinedMem,
  formatBatteryLine,
  formatCpuPercent,
  formatMemoryMb,
  formatTemperatureLine,
  nextLoadIntervalMs,
  shouldRunLoadSample,
} from "./flexLoad";
import type { FlexLoadSample } from "./types";

const emptySample: FlexLoadSample = {
  cpuAppsPercent: null,
  cpuAnyleapPercent: null,
  cpuRestPercent: null,
  cpuTotalPercent: null,
  memAppsMb: null,
  memAnyleapMb: null,
  memRestMb: null,
  memFreeMb: null,
  memTotalMb: null,
  apps: [],
  anyleapCpuPercent: null,
  anyleapMemMb: null,
  batteryLevel: null,
  batteryStatus: null,
  batteryCurrentMa: null,
  temperatureC: null,
  thermalStatus: null,
  memoryWarning: false,
  topMemoryApp: null,
};

describe("flexLoad helpers", () => {
  it("renders unreadable values as en dash, never zero", () => {
    expect(formatCpuPercent(null)).toBe("–");
    expect(formatCpuPercent(undefined)).toBe("–");
    expect(formatCpuPercent(Number.NaN)).toBe("–");
    expect(formatCpuPercent(0.4)).toBe("<1%");
    expect(formatCpuPercent(11.1)).toBe("11%");

    expect(formatMemoryMb(null)).toBe("–");
    expect(formatMemoryMb(265)).toBe("265 MB");
    expect(formatMemoryMb(1536)).toBe("1.5 GB");

    expect(formatBatteryLine(null, 750, "discharging")).toBe("–");
    expect(formatBatteryLine(69, null, "discharging")).toBe("69%");
    expect(formatBatteryLine(69, -750, "discharging")).toBe("69%, using 750 mA");
    expect(formatBatteryLine(69, 1500, "charging")).toBe("69%, charging");
    expect(formatBatteryLine(69, -1500, "charging")).toBe("69%, charging");
    expect(formatBatteryLine(100, 100, "full")).toBe("100%");
    expect(formatBatteryLine(69, 750, null)).toBe("69%");

    expect(formatTemperatureLine(null, "normal")).toBe("–");
    expect(formatTemperatureLine(36, null)).toBe("36 °C");
    expect(formatTemperatureLine(36, "normal")).toBe("36 °C, normal");

    expect(flexCombinedCpu(null)).toBeNull();
    expect(flexCombinedCpu({ ...emptySample, cpuAppsPercent: 5, cpuAnyleapPercent: null })).toBeNull();
    expect(flexCombinedCpu({ ...emptySample, cpuAppsPercent: 5, cpuAnyleapPercent: 3 })).toBe(8);
    expect(flexCombinedMem({ ...emptySample, memAppsMb: 500, memAnyleapMb: 250 })).toBe(750);
  });

  it("uses 15s closed, 3s CPU / 15s memory open, and pauses when hidden, minimised, or locked", async () => {
    expect(nextLoadIntervalMs(false)).toBe(LOAD_CLOSED_INTERVAL_MS);
    expect(nextLoadIntervalMs(true)).toBe(LOAD_OPEN_CPU_INTERVAL_MS);
    expect(shouldRunLoadSample({ panelOpen: true, hidden: true, minimized: false, locked: false })).toBe(false);
    expect(shouldRunLoadSample({ panelOpen: true, hidden: false, minimized: true, locked: false })).toBe(false);
    expect(shouldRunLoadSample({ panelOpen: true, hidden: false, minimized: false, locked: true })).toBe(false);
    expect(shouldRunLoadSample({ panelOpen: false, hidden: false, minimized: false, locked: false })).toBe(true);

    let t = 0;
    let panelOpen = true;
    let hidden = false;
    let minimized = false;
    let locked = false;
    const readLoad = vi.fn(async (_mem: boolean) => emptySample);
    const onSample = vi.fn();

    const poller = createLoadPoller({
      getSnapshot: () => ({ panelOpen, hidden, minimized, locked }),
      readState: async () => ({ displayOn: true, awake: true, locked }),
      readLoad,
      onSample,
      now: () => t,
    });

    // Open at t=0: reads CPU + memory.
    await poller.tick();
    expect(readLoad).toHaveBeenLastCalledWith(true);

    // At t=3s: CPU only.
    t = LOAD_OPEN_CPU_INTERVAL_MS;
    await poller.tick();
    expect(readLoad).toHaveBeenLastCalledWith(false);

    // Hidden, minimised, or locked: no readings at all.
    t = LOAD_OPEN_MEM_INTERVAL_MS;
    hidden = true;
    await poller.tick();
    hidden = false;
    minimized = true;
    await poller.tick();
    minimized = false;
    locked = true;
    await poller.tick();
    expect(readLoad).toHaveBeenCalledTimes(2);

    // Unlocked at t=15s: reads memory again.
    locked = false;
    await poller.tick();
    expect(readLoad).toHaveBeenCalledTimes(3);
    expect(readLoad).toHaveBeenLastCalledWith(true);

    // Closed: always includes memory.
    panelOpen = false;
    t += 5_000;
    await poller.tick();
    expect(readLoad).toHaveBeenLastCalledWith(true);
  });

  it("allows only one reading in flight at a time", async () => {
    let release!: () => void;
    const gate = new Promise<void>((res) => {
      release = res;
    });
    const readLoad = vi.fn(async () => {
      await gate;
      return emptySample;
    });
    const poller = createLoadPoller({
      getSnapshot: () => ({ panelOpen: true, hidden: false, minimized: false, locked: false }),
      readState: async () => ({ displayOn: true, awake: true, locked: false }),
      readLoad,
      onSample: vi.fn(),
    });

    const first = poller.tick();
    await Promise.resolve();
    const second = await poller.tick();
    expect(second).toBe(false);
    expect(readLoad).toHaveBeenCalledTimes(1);
    release();
    expect(await first).toBe(true);
  });
});
