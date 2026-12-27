import { ArrowRight, Square } from "lucide-react";
import type { RunningSession } from "@/lib/deviceOffers";
import { BatteryChip } from "./rack/DeviceConditionChips";
import { BUTTON, NOTE, STOP } from "./ui";

export const RUNNING_LABEL: Record<RunningSession["kind"], string> = {
  mirror: "Mirror",
  flex: "Flex",
  hifi: "High fidelity",
  camera: "Camera",
  audio: "Audio only",
};

/** "12:35", with the date when it is not today. */
export function clockTime(at: number): string {
  const date = new Date(at);
  const time = date.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  return date.toDateString() === new Date().toDateString()
    ? time
    : `${date.toLocaleDateString([], { day: "numeric", month: "short" })} ${time}`;
}

interface PhoneHeaderProps {
  name: string;
  androidVersion?: string | null;
  /** Both paths are gone: when the phone was last heard from, if this run knows. */
  online: boolean;
  lastSeen?: number;
  battery: { level: number | null; charging: boolean } | null;
  running: RunningSession[];
  onStop: (session: RunningSession) => void;
  onOpenPhone?: () => void;
}

export function PhoneHeader({
  name,
  androidVersion,
  online,
  lastSeen,
  battery,
  running,
  onStop,
  onOpenPhone,
}: PhoneHeaderProps) {
  return (
    <header className="space-y-2">
      <div className="flex flex-wrap items-center gap-3">
        <div className="min-w-0 flex-1">
          <h2 className="truncate text-base font-semibold text-text-strong">{name}</h2>
          <div className={`flex flex-wrap items-center gap-x-2 gap-y-1 ${NOTE}`}>
            {androidVersion && <span>{`Android ${androidVersion}`}</span>}
            {androidVersion && <span aria-hidden="true">·</span>}
            {online ? (
              <BatteryChip battery={battery} showUnknown />
            ) : (
              <span>{lastSeen ? `Last seen ${clockTime(lastSeen)}` : "Not connected"}</span>
            )}
          </div>
        </div>
        {onOpenPhone && (
          <button type="button" className={BUTTON} onClick={onOpenPhone}>
            Open Phone
            <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
          </button>
        )}
      </div>
      {running.map((session) => (
        <div
          key={session.sessionId ?? session.kind}
          className="flex flex-wrap items-center gap-3 rounded-lg border border-gold-400/50 bg-ink-900 px-3 py-2"
        >
          <span role="status" className="flex-1 text-xs font-medium text-gold-400">
            {`${RUNNING_LABEL[session.kind]} running`}
          </span>
          <button
            type="button"
            className={STOP}
            aria-label={`Stop ${RUNNING_LABEL[session.kind]}`}
            onClick={() => onStop(session)}
          >
            <Square className="h-3 w-3 fill-current" aria-hidden="true" />
            Stop
          </button>
        </div>
      ))}
    </header>
  );
}
