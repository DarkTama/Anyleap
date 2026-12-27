import { describe, expect, it } from "vitest";
import {
  isNativeVcamSession,
  isStaleSessionExit,
  lastWindowedSessionEnded,
} from "./mirrorWindowPlan";
import type { SessionInfo } from "./types";

const makeSession = (id: string, serial: string): SessionInfo => ({
  id,
  serial,
  pid: 1000,
  started_at: 1,
  mode: "display",
  recording_path: null,
});

describe("mirrorWindowPlan", () => {
  it("does not report the last session ended when a replacement session is already active or restarting", () => {
    const newSession = makeSession("s2", "192.168.1.24:36431");

    expect(
      lastWindowedSessionEnded({
        exitedSerial: "192.168.1.24:36431",
        activeSessions: [newSession],
        restartingSerials: new Set(),
      }),
    ).toBe(false);

    expect(
      lastWindowedSessionEnded({
        exitedSerial: "192.168.1.24:36431",
        activeSessions: [],
        restartingSerials: new Set(["192.168.1.24:36431"]),
      }),
    ).toBe(false);

    expect(
      lastWindowedSessionEnded({
        exitedSerial: "192.168.1.24:36431",
        activeSessions: [],
        restartingSerials: new Set(),
      }),
    ).toBe(true);
  });

  it("treats delayed session-exited from an older spawn as stale when a newer session is active or restarting", () => {
    const newSession = makeSession("s-new", "SER1");
    expect(
      isStaleSessionExit({
        exitedId: "s-old",
        exitedSerial: "SER1",
        activeSessions: [newSession],
      }),
    ).toBe(true);

    expect(
      isStaleSessionExit({
        exitedId: "s-old",
        exitedSerial: "SER1",
        activeSessions: [],
        restartingSessionIdForSerial: "s-mid",
      }),
    ).toBe(true);

    // When the currently restarting session itself fails to respawn, it is NOT stale.
    expect(
      isStaleSessionExit({
        exitedId: "s-mid",
        exitedSerial: "SER1",
        activeSessions: [],
        restartingSessionIdForSerial: "s-mid",
      }),
    ).toBe(false);
  });

  it("treats native vcam-* sessions as headless, not as a windowed session", () => {
    const vcamSession = { ...makeSession("vcam-1234", "SER1"), mode: "camera" as const };
    expect(isNativeVcamSession(vcamSession)).toBe(true);
    expect(isNativeVcamSession(makeSession("s-1", "SER1"))).toBe(false);
    expect(
      lastWindowedSessionEnded({
        exitedSerial: "SER1",
        activeSessions: [vcamSession],
        restartingSerials: new Set(),
      }),
    ).toBe(true);
  });
});
