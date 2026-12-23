import { useCallback, useEffect, useState } from "react";
import { X } from "lucide-react";
import { listen } from "@tauri-apps/api/event";
import {
  onPhoneLinkTransfer,
  phoneLinkCancelTransfer,
  phoneLinkCanSendFiles,
  phoneLinkSendFiles,
} from "@/lib/tauri";
import {
  applyTransfer,
  isOver,
  progressLine,
  resultLine,
  rowsFor,
  whyText,
  type SendRow,
} from "@/lib/companionSend";

const REFRESH = ["phone-link-status", "phone-link-changed"];

/** Whether files can go to this phone over the Companion now, and what is being sent. */
export function useCompanionSend(serial: string | null) {
  const [canSend, setCanSend] = useState(false);
  const [rows, setRows] = useState<SendRow[]>([]);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    setRows([]);
    setError(null);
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
    onPhoneLinkTransfer((e) => setRows((r) => applyTransfer(r, e)))
      .then((un) => (gone ? un() : unlisten.push(un)))
      .catch(() => {});
    return () => {
      gone = true;
      unlisten.forEach((un) => un());
    };
  }, [serial]);

  const send = useCallback(
    async (paths: string[]) => {
      if (!serial || paths.length === 0) return;
      setError(null);
      try {
        const files = await phoneLinkSendFiles(serial, paths);
        const fresh = rowsFor(files);
        setRows((old) => [...old.filter(isOver), ...fresh]);
      } catch (e) {
        setError(String(e));
      }
    },
    [serial],
  );

  const cancel = useCallback((id: number) => void phoneLinkCancelTransfer(id).catch(() => {}), []);
  const cancelAll = useCallback(
    () => rows.filter((r) => !isOver(r)).forEach((r) => cancel(r.id)),
    [rows, cancel],
  );
  const dismiss = useCallback(() => {
    setRows((r) => r.filter((x) => !isOver(x)));
    setError(null);
  }, []);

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
