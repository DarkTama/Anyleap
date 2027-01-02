import { useEffect, useRef } from "react";
import { Cpu, Gauge, X } from "lucide-react";
import { cn } from "@/lib/utils";
import type { FlexLoadSample, FlexTask } from "@/lib/types";
import { AppIcon, displayAppName } from "./FlexTaskbar";
import {
  DASH,
  flexCombinedCpu,
  flexCombinedMem,
  formatBatteryLine,
  formatCpuPercent,
  formatMemoryMb,
  formatTemperatureLine,
} from "@/lib/flexLoad";

export const FLEX_LOAD_PANEL_WIDTH = 290;

export function FlexLoadMeterButton({
  sample,
  open,
  narrow = false,
  onToggle,
}: {
  sample: FlexLoadSample | null;
  open: boolean;
  narrow?: boolean;
  onToggle: () => void;
}) {
  const cpu = flexCombinedCpu(sample);
  const mem = flexCombinedMem(sample);
  const warn = !!sample?.memoryWarning;

  return (
    <button
      type="button"
      aria-expanded={open}
      aria-label={`Phone load: ${formatCpuPercent(cpu)}, ${formatMemoryMb(mem)}`}
      title="Load of Flex on the phone"
      onClick={onToggle}
      className={cn(
        "btn-tactile flex h-10 shrink-0 cursor-pointer items-center gap-2 rounded-[10px] px-3 whitespace-nowrap tabular-nums hover:bg-ink-800 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-gold-400",
        open && "bg-ink-800 text-text-strong",
        warn ? "text-status-warning" : !open && "text-text",
      )}
    >
      <Gauge className="h-[18px] w-[18px] shrink-0" aria-hidden="true" />
      {!narrow && <span>Flex</span>}
      <span>{formatCpuPercent(cpu)}</span>
      {!narrow && <span>· {formatMemoryMb(mem)}</span>}
    </button>
  );
}

function StackedBar({
  title,
  summary,
  segments,
  max,
  format,
}: {
  title: string;
  summary: string;
  segments: Array<{ label: string; value: number | null; color: string }>;
  max: number | null;
  format: (v: number | null) => string;
}) {
  return (
    <div className="mt-3.5">
      <div className="flex items-baseline justify-between gap-2">
        <span className="font-semibold text-text-strong">{title}</span>
        <span className="text-text">{summary}</span>
      </div>
      <div
        aria-hidden="true"
        className="my-1.5 flex h-2.5 gap-0.5 overflow-hidden rounded-[5px] bg-ink-800"
      >
        {segments.map((seg) => {
          const pct =
            max && max > 0 && seg.value !== null && seg.value > 0
              ? Math.min(100, (seg.value / max) * 100)
              : 0;
          return (
            <span
              key={seg.label}
              className="block h-full"
              style={{ width: `${pct}%`, backgroundColor: seg.color }}
            />
          );
        })}
      </div>
      <div className="flex flex-wrap gap-x-3.5 gap-y-0.5 text-xs text-text">
        {segments.map((seg) => (
          <span key={seg.label} className="inline-flex items-center gap-1.5">
            <span
              aria-hidden="true"
              className="inline-block h-2 w-2 rounded-[2px]"
              style={{ backgroundColor: seg.color }}
            />
            {seg.label} {format(seg.value)}
          </span>
        ))}
      </div>
    </div>
  );
}

export interface FlexLoadPanelProps {
  sample: FlexLoadSample | null;
  tasks: FlexTask[];
  labels?: Record<string, string>;
  icons?: Record<string, string | null>;
  narrow?: boolean;
  onClosePanel: () => void;
  onCloseApp: (task: number) => void;
  /** What the panel takes from the picture: its width beside it, its height below; 0, 0 when gone. */
  onSize?: (widthPx: number, heightPx: number) => void;
}

/** Side panel showing what Flex costs the phone (SPEC-47 §3). */
export function FlexLoadPanel({
  sample,
  tasks,
  labels,
  icons,
  narrow = false,
  onClosePanel,
  onCloseApp,
  onSize,
}: FlexLoadPanelProps) {
  const asideRef = useRef<HTMLElement>(null);
  const onSizeRef = useRef(onSize);
  onSizeRef.current = onSize;
  useEffect(() => {
    const el = asideRef.current;
    if (!el) return;
    const report = () => {
      const rect = el.getBoundingClientRect();
      if (narrow) onSizeRef.current?.(0, Math.round(rect.height));
      else onSizeRef.current?.(Math.round(rect.width), 0);
    };
    report();
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(report);
    observer?.observe(el);
    return () => {
      observer?.disconnect();
      onSizeRef.current?.(0, 0);
    };
  }, [narrow]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      // Typed into a Flex through the phone helper, it is the phone's key.
      if (e.key === "Escape" && !(e.target instanceof HTMLTextAreaElement)) {
        e.preventDefault();
        onClosePanel();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [onClosePanel]);

  const byPkg = new Map((sample?.apps ?? []).map((a) => [a.package, a]));
  // One app, one set of numbers, however many windows of it are open.
  const groups = [...new Set(tasks.map((t) => t.package))]
    .sort((a, b) => (byPkg.get(b)?.memMb ?? -1) - (byPkg.get(a)?.memMb ?? -1))
    .map((pkg) => tasks.filter((t) => t.package === pkg));

  const topName = sample?.topMemoryApp
    ? displayAppName(sample.topMemoryApp, labels)
    : null;
  const cpuSummary =
    sample?.cpuTotalPercent !== null && sample?.cpuTotalPercent !== undefined
      ? `${formatCpuPercent(sample.cpuTotalPercent)} in use`
      : DASH;
  const memSummary =
    sample?.memFreeMb !== null &&
    sample?.memFreeMb !== undefined &&
    sample?.memTotalMb !== null &&
    sample?.memTotalMb !== undefined
      ? `${formatMemoryMb(sample.memFreeMb)} free of ${formatMemoryMb(sample.memTotalMb)}`
      : DASH;

  return (
    <aside
      ref={asideRef}
      aria-label="Phone load"
      className={cn(
        "shrink-0 overflow-y-auto bg-ink-950 px-3.5 pt-3.5 pb-4 text-[13px] text-text tabular-nums",
        narrow
          ? "order-3 h-[55%] w-full border-t border-ink-700"
          : "h-full w-[290px] border-l border-ink-700",
      )}
    >
      <div className="flex items-center justify-between gap-2">
        <h3 className="m-0 text-sm font-semibold text-text-strong">Phone load</h3>
        <button
          type="button"
          aria-label="Close panel"
          onClick={onClosePanel}
          className="btn-tactile grid h-7 w-7 cursor-pointer place-items-center rounded-md text-text-muted hover:bg-ink-800 hover:text-text-strong focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-gold-400"
        >
          <X className="h-3.5 w-3.5" aria-hidden="true" />
        </button>
      </div>

      {sample?.memoryWarning && (
        <div
          role="status"
          className="mt-3 rounded-lg bg-status-warning-bg px-3 py-2 text-xs text-status-warning"
        >
          The phone has {formatMemoryMb(sample.memFreeMb)} of memory left. Android may close apps by
          itself.{topName ? ` ${topName} uses the most.` : ""}
        </div>
      )}

      <StackedBar
        title="Processor"
        summary={cpuSummary}
        max={100}
        format={formatCpuPercent}
        segments={[
          {
            label: "Apps in Flex",
            value: sample?.cpuAppsPercent ?? null,
            color: "var(--gold-400)",
          },
          {
            label: "AnyLeap",
            value: sample?.cpuAnyleapPercent ?? null,
            color: "var(--mist-300)",
          },
          {
            label: "Rest of phone",
            value: sample?.cpuRestPercent ?? null,
            color: "var(--ink-700)",
          },
        ]}
      />

      <StackedBar
        title="Memory"
        summary={memSummary}
        max={sample?.memTotalMb ?? null}
        format={formatMemoryMb}
        segments={[
          {
            label: "Apps in Flex",
            value: sample?.memAppsMb ?? null,
            color: "var(--gold-400)",
          },
          {
            label: "AnyLeap",
            value: sample?.memAnyleapMb ?? null,
            color: "var(--mist-300)",
          },
          {
            label: "Rest of phone",
            value: sample?.memRestMb ?? null,
            color: "var(--ink-700)",
          },
        ]}
      />

      <table className="mt-4 w-full border-collapse">
        <thead>
          <tr className="text-xs font-medium text-text-muted">
            <th className="pb-1 text-left font-medium">In Flex</th>
            <th className="pb-1 pl-3 text-right font-medium">CPU</th>
            <th className="pb-1 pl-3 text-right font-medium">Memory</th>
            <th className="pb-1 pl-1" aria-label="Close" />
          </tr>
        </thead>
        <tbody>
          {groups.flatMap((group) => group.map((t, index) => {
            const name = displayAppName(t.package, labels);
            const appLoad = byPkg.get(t.package);
            return (
              <tr key={t.task} className="border-t border-ink-800">
                <td className="w-[99%] max-w-0 py-1.5 text-left">
                  <div className="flex min-w-0 items-center gap-2">
                    <AppIcon pkg={t.package} name={name} iconUrl={icons?.[t.package]} size="sm" />
                    <span className="truncate">{name}</span>
                  </div>
                </td>
                {index === 0 && (
                  <>
                    <td rowSpan={group.length} className="py-1.5 pl-3 text-right whitespace-nowrap">
                      {formatCpuPercent(appLoad?.cpuPercent)}
                    </td>
                    <td rowSpan={group.length} className="py-1.5 pl-3 text-right whitespace-nowrap">
                      {formatMemoryMb(appLoad?.memMb)}
                    </td>
                  </>
                )}
                <td className="py-1.5 pl-1 text-right">
                  <button
                    type="button"
                    aria-label={`Close ${name}`}
                    title={`Close ${name}`}
                    onClick={() => onCloseApp(t.task)}
                    className="grid h-6 w-6 cursor-pointer place-items-center rounded-md text-text-muted hover:bg-status-danger-solid hover:text-text-strong focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-gold-400"
                  >
                    <X className="h-3.5 w-3.5" aria-hidden="true" />
                  </button>
                </td>
              </tr>
            );
          }))}
          <tr className="border-t border-ink-800">
            <td className="w-[99%] max-w-0 py-1.5 text-left">
              <div className="flex min-w-0 items-center gap-2">
                <span
                  aria-hidden="true"
                  className="grid h-[22px] w-[22px] shrink-0 place-items-center rounded-md bg-ink-700 text-text-strong"
                >
                  <Cpu className="h-3 w-3" />
                </span>
                <span className="truncate">Picture to PC</span>
              </div>
            </td>
            <td className="py-1.5 pl-3 text-right whitespace-nowrap">
              {formatCpuPercent(sample?.anyleapCpuPercent)}
            </td>
            <td className="py-1.5 pl-3 text-right whitespace-nowrap">
              {formatMemoryMb(sample?.anyleapMemMb)}
            </td>
            <td />
          </tr>
        </tbody>
      </table>

      <p className="mt-3 text-[11px] leading-snug text-text-muted">
        Composing and video encoding by Android count as rest of the phone.
      </p>

      <dl className="mt-3 grid grid-cols-[1fr_auto] gap-x-3 gap-y-1 border-t border-ink-700 pt-2.5 text-xs">
        <dt className="text-text-muted">Battery</dt>
        <dd className="m-0 text-text">
          {formatBatteryLine(
            sample?.batteryLevel,
            sample?.batteryCurrentMa,
            sample?.batteryStatus,
          )}
        </dd>
        <dt className="text-text-muted">Temperature</dt>
        <dd className="m-0 text-text">
          {formatTemperatureLine(sample?.temperatureC, sample?.thermalStatus)}
        </dd>
      </dl>
    </aside>
  );
}
