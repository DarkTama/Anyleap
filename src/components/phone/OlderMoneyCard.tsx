import { useState } from "react";

export interface OlderMoneyCardProps {
  /** Rows only this PC has that the phone can take. */
  count: number;
  /** Rows only this PC has that it cannot. */
  refused: number;
  /** A send is already running. */
  adding: boolean;
  onAdd: () => Promise<void>;
}

/** Rows this PC read before the phone's Money book began, and the click that sends them. */
export function OlderMoneyCard({ count, refused, adding, onAdd }: OlderMoneyCardProps) {
  const [running, setRunning] = useState(false);
  const [error, setError] = useState<string | null>(null);
  if (!count && !refused) return null;
  const busy = running || adding;
  const shown = count || refused;

  const add = async () => {
    setRunning(true);
    setError(null);
    try {
      await onAdd();
    } catch (e) {
      setError(String(e));
    } finally {
      setRunning(false);
    }
  };

  return (
    <section
      data-testid="money-older"
      className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-ink-700 bg-ink-900 p-3.5"
    >
      <div className="space-y-1">
        <h2 className="text-xs font-semibold text-text-strong">
          {shown} {shown === 1 ? "transaction is" : "transactions are"} only on this PC
        </h2>
        {count > 0 && (
          <p className="text-xs text-text-muted">
            Add {count === 1 ? "it" : "them"} to the phone and every PC paired with it shows the
            same Money. Nothing is removed here.
          </p>
        )}
        {refused > 0 && <p className="text-xs text-text-muted">{refused} can't be added</p>}
        {error && (
          <p role="alert" className="text-xs text-status-danger">
            {error}
          </p>
        )}
      </div>
      {count > 0 && (
        <button
          type="button"
          disabled={busy}
          onClick={() => void add()}
          className="btn-tactile rounded-lg border border-gold-400 bg-gold-400 px-3.5 py-2 text-xs font-semibold text-ink-950 hover:bg-gold-600 cursor-pointer disabled:cursor-default disabled:opacity-60"
        >
          {busy ? "Adding…" : "Add to the phone"}
        </button>
      )}
    </section>
  );
}
