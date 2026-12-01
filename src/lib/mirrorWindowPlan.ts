import type { SessionInfo } from "./types";

/** Returns `true` when the session is a headless native Windows virtual camera pipeline. */
export function isNativeVcamSession(session: SessionInfo): boolean {
  return session.id.startsWith("vcam-");
}

/** Canonical WebviewWindow label for an embedded mirror window. */
export function mirrorLabelForSerial(serial: string): string {
  return `mirror-${serial.replace(/[^a-zA-Z0-9_-]/g, "_")}`;
}

/**
 * Decide whether an exiting session's `session-exited` handler should close the
 * `mirror-<serial>` wrapper window. Returns `false` when a newer windowed session
 * for the same serial is active or an in-place restart is in progress.
 */
export function shouldCloseMirrorWindowOnExit(params: {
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
 * Decide whether an existing `mirror-*` WebviewWindow should remain open during
 * window reconciliation. Keeps windows for active windowed sessions and serials
 * currently undergoing an in-place restart (native vcam sessions are headless).
 */
export function shouldKeepMirrorWindowOpen(
  windowLabel: string,
  activeSessions: readonly SessionInfo[],
  restartingSerials: ReadonlySet<string>,
): boolean {
  for (const s of activeSessions) {
    if (!isNativeVcamSession(s) && mirrorLabelForSerial(s.serial) === windowLabel) {
      return true;
    }
  }
  for (const serial of restartingSerials) {
    if (mirrorLabelForSerial(serial) === windowLabel) {
      return true;
    }
  }
  return false;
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
