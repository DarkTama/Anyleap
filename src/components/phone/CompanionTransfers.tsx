import { useCallback, useEffect, useMemo, useState } from "react";
import { X } from "lucide-react";
import { listen } from "@tauri-apps/api/event";
import {
  phoneLinkCancelTransfer,
  phoneLinkCanSendFiles,
  phoneLinkSendFiles,
} from "@/lib/tauri";
import {
  isOver,
  progressLine,
  resultLine,
  whyText,
  type SendRow,
} from "@/lib/companionSend";
import { useCompanionSendStore } from "@/stores/companionSendStore";

const REFRESH = ["phone-link-status", "phone-link-changed"];

/** Whether files can go to this phone over the Companion now, and what is being sent to it.
 * The rows live in a store fed at app level, so they survive leaving this view. */
export function useCompanionSend(serial: string | null, deviceId: string | null) {
  const [canSend, setCanSend] = useState(false);
  const allRows = useCompanionSendStore((s) => s.rows);
  const error = useCompanionSendStore((s) => (deviceId ? (s.errors[deviceId] ?? null) : null));
  const rows = useMemo(
    () => (deviceId ? allRows.filter((r) => r.deviceId === deviceId) : []),
    [allRows, deviceId],
  );

  useEffect(() => {
    setCanSend(false);
    if (!serial) return;
    let gone = false;
    const check = () =>
      void phoneLinkCanSendFiles(serial)
        .then((ok) => !gone && setCanSend(Boolean(ok)))
        .catch(() => !gone && setCanSend(false));
    check();
    const unlisten: Array<() => void> = [];
    for (const name of REFRESH) {
      listen(name, check)
        .then((un) => (gone ? un() : unlisten.push(un)))
        .catch(() => {});
    }
    return () => {
      gone = true;
      unlisten.forEach((un) => un());
    };
  }, [serial]);

  const send = useCallback(
    async (paths: string[]) => {
      if (!serial || !deviceId || paths.length === 0) return;
      const store = useCompanionSendStore.getState();
      try {
        store.answered(deviceId, await phoneLinkSendFiles(serial, paths));
      } catch (e) {
        store.fail(deviceId, String(e));
      }
    },
    [serial, deviceId],
  );

  const cancelAll = useCallback(
    () =>
      rows
        .filter((r) => !isOver(r) && r.id > 0)
        .forEach((r) => void phoneLinkCancelTransfer(r.id).catch(() => {})),
    [rows],
  );
  const dismiss = useCallback(() => {
    if (deviceId) useCompanionSendStore.getState().dismiss(deviceId);
  }, [deviceId]);

  return { canSend, rows, error, send, cancelAll, dismiss };
}

interface Props {
  rows: SendRow[];
  error: string | null;
  phoneName: string;
  onCancel: () => void;
  onDismiss: () => void;
}

/** The progress row with Cancel, then a result per file. */
export function CompanionTransfers({ rows, error, phoneName, onCancel, onDismiss }: Props) {
  const going = progressLine(rows, phoneName);
  const result = resultLine(rows);
  if (!going && !result && !error) return null;
  const failed = rows.filter((r) => r.state !== "saved");
  return (
    <div
      role={error || failed.length > 0 ? "alert" : "status"}
      className="shrink-0 border-b border-ink-700 bg-ink-900 px-4 py-2 text-xs"
    >
      <div className="flex items-center gap-3">
        <span className="min-w-0 flex-1 truncate text-text-strong">{going ?? result ?? error}</span>
        {going ? (
          <button
            type="button"
            onClick={onCancel}
            className="btn-tactile cursor-pointer rounded-md border border-ink-700 bg-ink-800 px-2 py-0.5 text-[11px] text-text hover:border-gold-400"
          >
            Cancel
          </button>
        ) : (
          <button
            type="button"
            aria-label="Dismiss"
            onClick={onDismiss}
            className="cursor-pointer text-text-muted hover:text-text-strong"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        )}
      </div>
      {error && going && <p className="mt-1 text-status-danger">{error}</p>}
      {!going && failed.length > 0 && (
        <ul className="mt-1 space-y-0.5 text-text-muted">
          {failed.map((r) => (
            <li key={r.id}>
              {r.name}: {r.state === "cancelled" ? "Cancelled" : whyText(r.why)}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
