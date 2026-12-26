import type { SessionInfo } from "./types";

/** Returns `true` when the session is a headless native Windows virtual camera pipeline. */
export function isNativeVcamSession(session: SessionInfo): boolean {
  return session.id.startsWith("vcam-");
}

/**
 * Did an exit leave the serial without a windowed session? Its toggles are reset then. `false`
 * while a newer one is active or it restarts in place. The windows themselves are Rust's.
 */
export function lastWindowedSessionEnded(params: {
  exitedSerial: string;
  activeSessions: readonly SessionInfo[];
  restartingSerials: ReadonlySet<string>;
}): boolean {
  if (!params.exitedSerial) return false;
  if (params.restartingSerials.has(params.exitedSerial)) return false;
  return !params.activeSessions.some(
    (s) => s.serial === params.exitedSerial && !isNativeVcamSession(s),
  );
}

/**
 * Decide whether a `session-exited` event is stale because a newer session for the
 * same serial is already active or a different session id is undergoing restart.
 */
export function isStaleSessionExit(params: {
  exitedId: string;
  exitedSerial: string;
  activeSessions: readonly SessionInfo[];
  restartingSessionIdForSerial?: string;
}): boolean {
  if (!params.exitedSerial) return false;
  if (
    params.exitedId &&
    params.activeSessions.some(
      (s) => s.serial === params.exitedSerial && s.id !== params.exitedId,
    )
  ) {
    return true;
  }
  if (
    params.exitedId &&
    params.restartingSessionIdForSerial &&
    params.restartingSessionIdForSerial !== params.exitedId
  ) {
    return true;
  }
  return false;
}
