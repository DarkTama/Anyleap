/** Compact Ink & Gold 20-bar audio level sparkline. */
import { AUDIO_LEVEL_SAMPLES } from "@/components/phone/usePhoneAudioLevel";

const CLIP_LEVEL = 90;
const SIGNAL_LEVEL = 5;

function clampLevel(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.max(0, Math.min(100, Math.round(value)));
}

function barColor(level: number): string {
  if (level >= CLIP_LEVEL) return "bg-status-danger";
  if (level > 0) return "bg-gold-400";
  return "bg-ink-700";
}

export interface AudioLevelMeterProps {
  /** Recent levels (`0..=100`); the last 20 samples are drawn, padded with zeros. */
  levels: number[];
  className?: string;
}

export function AudioLevelMeter({ levels, className = "" }: AudioLevelMeterProps) {
  const samples = Array.from({ length: AUDIO_LEVEL_SAMPLES }, (_, i) => {
    const index = levels.length - AUDIO_LEVEL_SAMPLES + i;
    return clampLevel(index >= 0 ? (levels[index] ?? 0) : 0);
  });
  const current = samples[samples.length - 1] ?? 0;
  const clipping = current >= CLIP_LEVEL;
  const signal = current >= SIGNAL_LEVEL;
  const status = clipping ? "Clipping" : signal ? "Signal" : "Quiet";

  return (
    <div
      role="meter"
      aria-label="Audio level"
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={current}
      className={`flex items-center gap-2 rounded-lg border border-ink-700 bg-ink-950 px-2 py-1 ${className}`}
    >
      <div className="flex h-6 flex-1 items-end gap-[2px]" aria-hidden="true">
        {samples.map((level, i) => (
          <div
            key={i}
            data-level={level}
            className={`min-w-[2px] flex-1 rounded-sm transition-[height] duration-150 ease-out motion-reduce:transition-none ${barColor(level)}`}
            style={{ height: `${Math.max(8, level)}%` }}
          />
        ))}
      </div>
      <div className="flex shrink-0 items-center gap-1 text-[10px] font-medium text-text-muted">
        {signal && (
          <span
            data-testid="audio-level-live-dot"
            className={`h-1.5 w-1.5 rounded-full ${clipping ? "bg-status-danger" : "bg-gold-400"}`}
            aria-hidden="true"
          />
        )}
        <span>{status}</span>
        <span className="tabular-nums text-text">{current}%</span>
      </div>
    </div>
  );
}
