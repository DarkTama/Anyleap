import { Battery, BatteryCharging } from "lucide-react";

export function BatteryChip({
  battery,
  showUnknown = false,
}: {
  battery: { level: number | null; charging: boolean } | null;
  showUnknown?: boolean;
}) {
  if (!battery || battery.level === null || battery.level === undefined) {
    if (!showUnknown) return null;
    return (
      <span
        aria-label="Battery unknown"
        className="inline-flex items-center gap-1 rounded border border-ink-700 bg-ink-800 px-1.5 py-0.5 font-mono text-[11px] leading-[14px] text-text whitespace-nowrap"
      >
        <Battery className="h-3 w-3 text-text" />
        <span>—</span>
      </span>
    );
  }

  const isLow = battery.level <= 20;
  return (
    <span
      aria-label={`Battery ${battery.level} percent${battery.charging ? ", charging" : ""}`}
      className={`inline-flex items-center gap-1 rounded border px-1.5 py-0.5 font-mono text-[11px] leading-[14px] whitespace-nowrap ${
        isLow
          ? "border-transparent bg-status-warning-bg text-status-warning"
          : "border-ink-700 bg-ink-800 text-text"
      }`}
    >
      {battery.charging ? (
        <BatteryCharging
          className={`h-3 w-3 ${isLow ? "text-status-warning" : "text-status-success"}`}
        />
      ) : (
        <Battery className={`h-3 w-3 ${isLow ? "text-status-warning" : "text-text"}`} />
      )}
      <span>{battery.level}%</span>
    </span>
  );
}
