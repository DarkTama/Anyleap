import { useCallback, useEffect, useRef, useState } from "react";
import { phoneLinkSetDnd } from "@/lib/tauri";
import { DND_ACCESS_LINE, DND_ASKED_LINE, useCompanionDnd } from "./useCompanionDnd";

const ASKED_MS = 60_000;

interface CompanionDndCardProps {
  serial: string;
}

/** The phone's Do Not Disturb: shows what the phone reports and asks it to change. */
export function CompanionDndCard({ serial }: CompanionDndCardProps) {
  const dnd = useCompanionDnd(serial);
  const [busy, setBusy] = useState(false);
  const [asked, setAsked] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const currentSerial = useRef(serial);

  useEffect(() => {
    currentSerial.current = serial;
    setBusy(false);
    setAsked(false);
    setError(null);
  }, [serial]);

  // The asked line ends when the phone reports it off, or after a minute.
  useEffect(() => {
    if (dnd && !dnd.on) setAsked(false);
  }, [dnd]);
  useEffect(() => {
    if (!asked) return;
    const t = setTimeout(() => setAsked(false), ASKED_MS);
    return () => clearTimeout(t);
  }, [asked]);

  const change = useCallback(async () => {
    if (!dnd) return;
    const wanted = !dnd.on;
    setBusy(true);
    setError(null);
    setAsked(false);
    try {
      // The phone's own report updates the card; nothing is assumed here.
      const outcome = await phoneLinkSetDnd(serial, wanted);
      if (currentSerial.current === serial && outcome === "asked_on_phone") setAsked(true);
    } catch (e) {
      if (currentSerial.current === serial) setError(String(e));
    } finally {
      if (currentSerial.current === serial) setBusy(false);
    }
  }, [dnd, serial]);

  if (!dnd) return null;

  const needsAccess = dnd.connected && !dnd.canSet;
  const status = !dnd.connected ? "Phone is offline" : needsAccess ? null : dnd.on ? "On" : "Off";
  const disabled = !dnd.connected || !dnd.canSet || busy;

  return (
    <section
      aria-labelledby="ov-companion-dnd"
      className="rounded-xl border border-ink-700 bg-ink-900"
    >
      <div className="flex items-center justify-between gap-3 px-3.5 py-2.5">
        <div className="min-w-0">
          <h2 id="ov-companion-dnd" className="text-xs font-semibold text-text-strong">
            Do Not Disturb
          </h2>
          <p className="mt-0.5 text-xs text-text-muted">
            {needsAccess ? DND_ACCESS_LINE : status}
          </p>
        </div>
        <button
          type="button"
          role="switch"
          aria-checked={dnd.on}
          aria-label="Do Not Disturb"
          disabled={disabled}
          onClick={() => void change()}
          className={`btn-tactile relative inline-block h-[18px] w-8 shrink-0 rounded-full border-2 border-transparent transition-colors duration-150 ease-out cursor-pointer disabled:opacity-50 ${
            dnd.on ? "bg-gold-400" : "bg-ink-800 ring-1 ring-inset ring-ink-700"
          }`}
        >
          <span
            className={`block h-3.5 w-3.5 rounded-full transition-transform duration-150 ease-out ${
              dnd.on ? "translate-x-3.5 bg-ink-950" : "translate-x-0 bg-text-muted"
            }`}
          />
        </button>
      </div>
      {(error || asked) && (
        <div className="space-y-2 border-t border-ink-700 px-3.5 py-2.5">
          {error && (
            <div
              role="alert"
              className="rounded-lg border border-status-danger/40 bg-status-danger-bg px-3 py-2 text-xs text-status-danger"
            >
              {error}
            </div>
          )}
          {asked && (
            <p role="status" className="text-xs text-text-muted">
              {DND_ASKED_LINE}
            </p>
          )}
        </div>
      )}
    </section>
  );
}
