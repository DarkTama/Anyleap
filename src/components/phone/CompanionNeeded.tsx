import { Smartphone } from "lucide-react";

/** What a phone on adb without a connected Companion says, and what to do about it. */
export function companionNeededLine(paired: boolean): string {
  return paired
    ? "This phone's data comes through the Companion. Open AnyLeap on the phone."
    : "This phone's data comes through the Companion. Install AnyLeap on the phone if needed, open it and pair it with this PC.";
}

/** The empty state of Messages, Notifications, Gallery and Apps for such a phone. */
export function CompanionNeeded({
  paired,
  onOverview,
}: {
  paired: boolean;
  onOverview: () => void;
}) {
  return (
    <div className="flex flex-1 flex-col items-center justify-center p-8 text-center">
      <Smartphone className="mb-3 h-10 w-10 text-ink-700" />
      <p className="text-sm font-medium text-text-strong">Companion not connected</p>
      <p className="mt-1 max-w-md text-xs text-text-muted">{companionNeededLine(paired)}</p>
      <button
        type="button"
        onClick={onOverview}
        className="btn-tactile mt-3 rounded-lg border border-ink-700 bg-ink-800 px-3 py-1.5 text-xs font-medium text-gold-400 hover:border-gold-400 cursor-pointer"
      >
        Go to Overview
      </button>
    </div>
  );
}
