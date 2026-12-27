import type { SessionInfo } from "./types";

export type ControlSide = "embedded" | "floating";

/** Whether a control on `side` is that of `s`. */
export function onSide(s: SessionInfo, side: ControlSide): boolean {
  return side === "embedded" ? s.embedded !== false : s.embedded !== true && !s.windowless;
}

/**
 * The session of this phone that a control means: in a mirror window the one shown in it, on
 * the floating controls the newest one they belong to. Without a side, the mirroring, never
 * an app's own window while there is another. A mirroring goes before the camera.
 */
export function sessionFor(
  sessions: SessionInfo[],
  serial: string,
  side?: ControlSide,
): SessionInfo | undefined {
  const own = sessions
    .filter((s) => s.serial === serial)
    .sort(
      (a, b) =>
        Number(a.mode === "camera") - Number(b.mode === "camera") || b.started_at - a.started_at,
    );
  return (
    (side && own.find((s) => onSide(s, side))) ?? own.find((s) => !s.windowless) ?? own[0]
  );
}

/** The id to name to the backend: only when the phone has more than one session. */
export function sessionIdFor(
  sessions: SessionInfo[],
  serial: string,
  side?: ControlSide,
): string | undefined {
  if (sessions.filter((s) => s.serial === serial).length < 2) return undefined;
  return sessionFor(sessions, serial, side)?.id;
}
