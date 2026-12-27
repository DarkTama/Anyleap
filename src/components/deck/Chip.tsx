import { useCompanionLatency } from "@/lib/companionLatency";
import type { CompanionInfo } from "@/lib/types";

export type LatencyBand = "Good" | "Fair" | "Poor";

export function latencyBand(ms: number): LatencyBand {
  return ms < 50 ? "Good" : ms <= 150 ? "Fair" : "Poor";
}

type Tone = "plain" | "ok" | "warn" | "bad";

const TONES: Record<Tone, string> = {
  plain: "border-ink-700 bg-ink-800 text-text",
  ok: "border-transparent bg-status-success-bg text-status-success",
  warn: "border-transparent bg-status-warning-bg text-status-warning",
  bad: "border-transparent bg-status-danger-bg text-status-danger",
};

export function Chip({ tone = "plain", children }: { tone?: Tone; children: string }) {
  return (
    <span
      className={`inline-flex items-center rounded border px-1.5 py-0.5 font-mono text-[11px] leading-[14px] tabular-nums whitespace-nowrap ${TONES[tone]}`}
    >
      {children}
    </span>
  );
}

/** "Connected · 5 ms · Good", or "Not connected". */
export function CompanionStateChip({ companion }: { companion: CompanionInfo | null }) {
  const sample = useCompanionLatency((s) => (companion ? s.byDevice[companion.deviceId] : undefined));
  if (!companion) return <Chip>Not paired</Chip>;
  if (!companion.connected) return <Chip>Not connected</Chip>;
  const rtt = sample ?? companion.rttMs;
  if (rtt === null) return <Chip tone="ok">Connected</Chip>;
  const band = latencyBand(rtt);
  const tone: Tone = band === "Good" ? "ok" : band === "Fair" ? "warn" : "bad";
  return <Chip tone={tone}>{`Connected · ${rtt} ms · ${band}`}</Chip>;
}
