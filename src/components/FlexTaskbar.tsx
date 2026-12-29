import type { ReactNode } from "react";
import { Home, LayoutGrid, X } from "lucide-react";
import { cn } from "@/lib/utils";
import type { FlexTask } from "@/lib/types";

export const FLEX_TASKBAR_HEIGHT = 52;
export const FLEX_COMPACT_WIDTH = 620;
export const FLEX_COMPACT_APP_COUNT = 4;

const BADGE_COLORS = [
  "#2f6db5",
  "#2c7f86",
  "#a83e68",
  "#94762a",
  "#a5363c",
  "#c05a38",
  "#3b8557",
] as const;

export function isTaskbarCompact(taskCount: number, narrow: boolean): boolean {
  return narrow || taskCount > FLEX_COMPACT_APP_COUNT;
}

export function displayAppName(pkg: string, labels?: Record<string, string>): string {
  const known = labels?.[pkg]?.trim();
  if (known) return known;
  const parts = pkg.split(".").filter(Boolean);
  const tail = parts[parts.length - 1] ?? pkg;
  if (!tail) return pkg;
  return tail.charAt(0).toUpperCase() + tail.slice(1);
}

export function appInitial(name: string): string {
  const trimmed = name.trim();
  return (trimmed.charAt(0) || "?").toUpperCase();
}

export function appBadgeColor(pkg: string): string {
  let hash = 0;
  for (let i = 0; i < pkg.length; i++) {
    hash = (hash * 31 + pkg.charCodeAt(i)) | 0;
  }
  return BADGE_COLORS[Math.abs(hash) % BADGE_COLORS.length];
}

export function AppIcon({
  pkg,
  name,
  iconUrl,
  size = "md",
}: {
  pkg: string;
  name: string;
  iconUrl?: string | null;
  size?: "sm" | "md";
}) {
  const dim = size === "sm" ? "h-[22px] w-[22px] rounded-md text-[11px]" : "h-[30px] w-[30px] rounded-[9px] text-xs";
  if (iconUrl) {
    return (
      <img
        src={iconUrl}
        alt=""
        aria-hidden="true"
        className={cn(dim, "shrink-0 object-cover")}
      />
    );
  }
  return (
    <span
      aria-hidden="true"
      className={cn(dim, "grid shrink-0 place-items-center font-semibold text-text-strong")}
      style={{ backgroundColor: appBadgeColor(pkg) }}
    >
      {appInitial(name)}
    </span>
  );
}

export interface FlexTaskbarProps {
  tasks: FlexTask[];
  labels?: Record<string, string>;
  icons?: Record<string, string | null>;
  narrow?: boolean;
  onHome: (fromMouse: boolean) => void;
  onAllApps: (fromMouse: boolean) => void;
  onSwitch: (task: number, fromMouse: boolean) => void;
  onClose: (task: number) => void;
  rightSlot?: ReactNode;
}

/** Taskbar below the picture inside a Flex window (SPEC-47 §2). */
export function FlexTaskbar({
  tasks,
  labels,
  icons,
  narrow = false,
  onHome,
  onAllApps,
  onSwitch,
  onClose,
  rightSlot,
}: FlexTaskbarProps) {
  const compact = isTaskbarCompact(tasks.length, narrow);
  const anyFront = tasks.some((t) => t.front);

  return (
    <nav
      aria-label="Flex taskbar"
      className="flex h-[52px] shrink-0 items-center gap-1 border-t border-ink-700 bg-ink-900 px-2 text-[13px] text-text"
    >
      <button
        type="button"
        aria-label="Home"
        title="Home"
        onClick={(e) => onHome(e.detail > 0)}
        className={cn(
          "btn-tactile grid h-10 w-10 shrink-0 cursor-pointer place-items-center rounded-[10px] hover:bg-ink-800 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-gold-400",
          !anyFront ? "text-gold-400" : "text-text",
        )}
      >
        <Home className="h-[18px] w-[18px]" aria-hidden="true" />
      </button>

      <button
        type="button"
        aria-label="All apps"
        title="All apps"
        onClick={(e) => onAllApps(e.detail > 0)}
        className="btn-tactile grid h-10 w-10 shrink-0 cursor-pointer place-items-center rounded-[10px] text-text hover:bg-ink-800 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-gold-400"
      >
        <LayoutGrid className="h-[18px] w-[18px]" aria-hidden="true" />
      </button>

      <span role="separator" aria-orientation="vertical" className="mx-1 h-6 w-px shrink-0 bg-ink-700" />

      <div
        className="flex h-full min-w-0 flex-1 items-center gap-1 overflow-x-auto"
        style={{ scrollbarWidth: "none" }}
        data-compact={compact ? "true" : "false"}
      >
        {tasks.length === 0 ? (
          <span className="whitespace-nowrap px-2 text-text-muted">No apps open</span>
        ) : (
          tasks.map((t) => {
            const name = displayAppName(t.package, labels);
            const showClose = !compact || t.front;
            return (
              <div
                key={t.task}
                data-task-id={t.task}
                onMouseDown={(e) => {
                  if (e.button === 1) e.preventDefault();
                }}
                onAuxClick={(e) => {
                  if (e.button === 1) {
                    e.preventDefault();
                    onClose(t.task);
                  }
                }}
                className={cn(
                  "relative flex h-10 items-center rounded-[10px] hover:bg-ink-800",
                  compact ? "shrink-0" : "min-w-[78px] max-w-[168px] flex-1 basis-[168px]",
                  t.front && "bg-ink-800 text-text-strong",
                )}
              >
                <button
                  type="button"
                  aria-label={name}
                  aria-current={t.front ? "true" : undefined}
                  title={name}
                  onClick={(e) => onSwitch(t.task, e.detail > 0)}
                  className={cn(
                    "flex h-full min-w-0 flex-1 cursor-pointer items-center gap-2 rounded-[10px] text-left focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-gold-400",
                    compact ? "px-1.5" : "pl-1.5",
                  )}
                >
                  <AppIcon pkg={t.package} name={name} iconUrl={icons?.[t.package]} />
                  {!compact && <span className="truncate">{name}</span>}
                </button>
                {showClose && (
                  <button
                    type="button"
                    aria-label={`Close ${name}`}
                    title={`Close ${name}`}
                    onClick={() => onClose(t.task)}
                    className={cn(
                      "grid h-10 shrink-0 cursor-pointer place-items-center rounded-[10px] text-text-muted hover:bg-status-danger-solid hover:text-text-strong focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-gold-400",
                      compact ? "w-[26px]" : "w-8",
                    )}
                  >
                    <X className="h-3.5 w-3.5" aria-hidden="true" />
                  </button>
                )}
                {t.front && (
                  <span
                    aria-hidden="true"
                    className="pointer-events-none absolute right-3 bottom-0 left-3 h-0.5 rounded-sm bg-gold-400"
                  />
                )}
              </div>
            );
          })
        )}
      </div>

      {rightSlot}
    </nav>
  );
}
