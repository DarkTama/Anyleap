/** A short notice in a screen window, with one optional button (for example Show in folder). */
import { useCallback, useEffect, useRef, useState } from "react";

export interface ScreenNoticeOptions {
  actionLabel?: string;
  onAction?: () => void;
  tone?: "info" | "error";
}

export interface ScreenNoticeData extends ScreenNoticeOptions {
  text: string;
}

export function useScreenNotice(ms = 8000) {
  const [notice, setNotice] = useState<ScreenNoticeData | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const clear = useCallback(() => {
    clearTimeout(timer.current);
    timer.current = undefined;
  }, []);
  useEffect(() => clear, [clear]);

  const notify = useCallback(
    (text: string, options: ScreenNoticeOptions = {}) => {
      clear();
      setNotice({ text, ...options });
      timer.current = setTimeout(() => {
        setNotice(null);
        timer.current = undefined;
      }, ms);
    },
    [clear, ms],
  );
  const dismiss = useCallback(() => {
    clear();
    setNotice(null);
  }, [clear]);

  return { notice, notify, dismiss };
}

export function ScreenNoticeView({
  notice,
  onDismiss,
}: {
  notice: ScreenNoticeData | null;
  onDismiss: () => void;
}) {
  if (!notice) return null;
  const error = notice.tone === "error";
  return (
    <div
      role={error ? "alert" : "status"}
      className={`popover-panel fixed bottom-4 left-1/2 z-50 flex max-w-[calc(100vw-2rem)] -translate-x-1/2 items-center gap-3 rounded-lg border bg-ink-800 px-3 py-1.5 text-xs shadow-elevated ${
        error ? "border-status-danger/60 text-status-danger" : "border-gold-400/50 text-gold-400"
      }`}
    >
      <span className="min-w-0 truncate">{notice.text}</span>
      {notice.actionLabel && notice.onAction && (
        <button
          type="button"
          onClick={() => {
            notice.onAction?.();
            onDismiss();
          }}
          className="btn-tactile shrink-0 cursor-pointer rounded border border-gold-400/60 px-2 py-0.5 font-semibold text-gold-400 hover:bg-ink-700"
        >
          {notice.actionLabel}
        </button>
      )}
    </div>
  );
}
