/** The one row that names what is missing for the rest (SPEC-44 §3.4, §4). */
import { useState } from "react";
import { CompanionInstallCard } from "@/components/phone/CompanionInstallCard";
import type { PhoneOffers } from "@/lib/deviceOffers";
import { BUTTON, CARD, HEADING, NOTE, PRIMARY } from "./ui";

interface MissingRowProps {
  offers: PhoneOffers;
  /** On USB, and the phone still asks whether to trust this PC. */
  unauthorized: boolean;
  adbSerial: string | null;
  phoneName: string;
  busy: boolean;
  onTryNow: () => void;
  onOpenPair?: () => void;
}

export function MissingRow({ offers, unauthorized, adbSerial, phoneName, busy, onTryNow, onOpenPair }: MissingRowProps) {
  const [steps, setSteps] = useState(false);
  const { missing, neverPaired } = offers;
  if (!missing) return null;

  const row = (title: string, text: string, button?: React.ReactNode) => (
    <div className={`${CARD} flex flex-wrap items-center gap-3`}>
      <div className="min-w-0 flex-1 basis-56">
        <h4 className={HEADING}>{title}</h4>
        <p className={NOTE}>{text}</p>
      </div>
      {button}
    </div>
  );

  if (missing === "debugging") {
    // What already works through the phone helper (SPEC-45, SPEC-50) needs nothing.
    const works = (id: "mirror" | "flex") => offers.ready.some((c) => c.id === id && c.link);
    const rest = [
      !works("mirror") && "Mirror with control",
      !works("flex") && "Flex",
      !offers.ready.some((c) => c.id === "audio") && "Audio only",
    ].filter(Boolean);
    if (rest.length === 0) return null;
    const pairs = neverPaired && onOpenPair;
    return (
      <section className="space-y-2" aria-label="Needs debugging">
        <h3 className={HEADING}>Needs debugging</h3>
        {row(
          rest.join(", "),
          neverPaired
            ? "Turn on Wireless debugging on the phone, then pair this PC with it once."
            : "Turn on Wireless debugging on the phone. AnyLeap connects by itself.",
          <button
            type="button"
            className={BUTTON}
            aria-expanded={pairs ? undefined : steps}
            onClick={() => (pairs ? onOpenPair() : setSteps(!steps))}
          >
            Show how
          </button>,
        )}
        {steps && !pairs && (
          <ol className={`${CARD} list-decimal space-y-1 pl-8 text-xs text-text`}>
            <li>On the phone, open Settings, then Developer options.</li>
            <li>Turn on Wireless debugging, on the same Wi-Fi as this PC.</li>
            <li>AnyLeap connects by itself. If it does not, use More, then Reconnect.</li>
          </ol>
        )}
      </section>
    );
  }

  if (missing === "companion") {
    return (
      <section className="space-y-2" aria-label="Needs the Companion">
        <h3 className={HEADING}>Needs the Companion</h3>
        <div className={`${CARD} space-y-2.5`}>
          <div>
            <h4 className={HEADING}>Messages, notifications, Money, gallery</h4>
            <p className={NOTE}>They come through AnyLeap Companion on the phone.</p>
          </div>
          {adbSerial && (
            <CompanionInstallCard
              key={adbSerial}
              serial={adbSerial}
              deviceName={phoneName}
              onPair={onOpenPair}
              row
            />
          )}
        </div>
      </section>
    );
  }

  // A saved phone still has its starts, which connect first.
  const heading = offers.ready.length > 0 ? "Not connected yet" : "Nothing can start yet";
  return (
    <section className="space-y-2" aria-label={heading}>
      <h3 className={HEADING}>{heading}</h3>
      {row(
        unauthorized ? "The phone waits for your answer" : "The phone is out of reach",
        unauthorized
          ? "Allow USB debugging in the question on the phone."
          : "AnyLeap keeps trying. Check that the phone is on and on the same Wi-Fi.",
        <button type="button" className={PRIMARY} disabled={busy} onClick={onTryNow}>
          Try now
        </button>,
      )}
    </section>
  );
}
