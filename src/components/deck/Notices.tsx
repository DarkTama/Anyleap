/** Questions and warnings, above the path cards. */
import { useState } from "react";
import { TriangleAlert } from "lucide-react";
import { PAIR_WIRELESS_LABEL } from "@/lib/deviceStatus";
import { syncDevicesAndMigrate } from "@/lib/deviceSync";
import { phoneLinkAnswer } from "@/lib/tauri";
import type { CompanionInfo } from "@/lib/types";
import { BUTTON, CARD, PRIMARY } from "./ui";

const DANGER = "rounded-xl border border-status-danger/40 bg-status-danger-bg px-4 py-3 text-xs text-status-danger";

export function Notices({
  companion,
  repairMessage,
  onOpenPair,
}: {
  companion: CompanionInfo | null;
  repairMessage: string | null;
  onOpenPair?: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const question = companion?.linkQuestion;

  const answer = async (same: boolean) => {
    if (!companion || !question) return;
    setBusy(true);
    setError(null);
    try {
      await phoneLinkAnswer(companion.deviceId, question.hwSerial, same);
      await syncDevicesAndMigrate(undefined, undefined, { force: true });
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      {companion?.connected && companion.foreignAdb && (
        <div role="alert" className={DANGER}>
          <p className="flex items-center gap-2 font-semibold">
            <TriangleAlert className="h-4 w-4 shrink-0" aria-hidden="true" />
            Another device is connected to this phone over debugging
          </p>
          <p className="mt-1">
            It is not one of your paired PCs. Check the phone and turn debugging off if you don't
            recognise it.
          </p>
        </div>
      )}
      {question && (
        <section className={CARD} aria-label="Link this phone">
          <p className="text-xs text-text-strong">
            Is {companion.name} the same phone as {question.model}?
          </p>
          <div className="mt-2 flex gap-2">
            <button type="button" className={BUTTON} disabled={busy} onClick={() => void answer(true)}>
              Same phone
            </button>
            <button type="button" className={BUTTON} disabled={busy} onClick={() => void answer(false)}>
              No
            </button>
          </div>
          {error && (
            <p role="alert" className="mt-2 text-xs text-status-danger">
              {error}
            </p>
          )}
        </section>
      )}
      {repairMessage && (
        <div role="alert" className={`${DANGER} flex flex-wrap items-center justify-between gap-2`}>
          <span>{repairMessage}</span>
          {onOpenPair && (
            <button type="button" className={PRIMARY} onClick={onOpenPair}>
              {PAIR_WIRELESS_LABEL}
            </button>
          )}
        </div>
      )}
    </>
  );
}
