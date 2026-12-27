import { useState } from "react";
import { Check, Pencil, Play, RefreshCw, Square, X } from "lucide-react";
import type { Running } from "@/lib/deviceOffers";
import { Chip } from "../Chip";
import { BUTTON, STOP } from "../ui";
import { BatteryChip } from "./DeviceConditionChips";

const RUNNING_CHIP: Record<Running, string> = {
  mirror: "Mirroring",
  flex: "Mirroring",
  hifi: "Mirroring",
  camera: "Camera on",
  audio: "Audio on",
};

interface DeviceListItemProps {
  name: string;
  /** Under a nickname: what the phone is. */
  realName?: string;
  nickname: string;
  isSelected: boolean;
  companion: boolean;
  debugging: boolean;
  running: Running[];
  reconnecting: boolean;
  pairAgain: boolean;
  foreignDebugger: boolean;
  battery: { level: number | null; charging: boolean } | null;
  /** The one thing the row can start or stop right now. */
  action: { label: string; stop?: boolean; reconnect?: boolean; run: () => void } | null;
  busy: boolean;
  onSelect: () => void;
  onRename: (name: string) => void;
}

export function DeviceListItem(props: DeviceListItemProps) {
  const { name, realName, isSelected, action } = props;
  const [draft, setDraft] = useState<string | null>(null);
  const save = () => {
    if (draft !== null) props.onRename(draft);
    setDraft(null);
  };
  const offline = !props.companion && !props.debugging;

  return (
    <div
      onClick={props.onSelect}
      className={`rounded-xl border p-2.5 cursor-pointer ${
        isSelected ? "border-gold-400 bg-ink-800" : "border-ink-700 bg-ink-950 hover:border-text-muted"
      }`}
    >
      {draft === null ? (
        <div className="flex items-start gap-1">
          <button
            type="button"
            aria-current={isSelected ? "true" : undefined}
            onClick={props.onSelect}
            className="min-w-0 flex-1 cursor-pointer text-left"
          >
            <span className="block truncate text-xs font-semibold text-text-strong">{name}</span>
          </button>
          <button
            type="button"
            aria-label={`Rename ${name}`}
            onClick={(e) => {
              e.stopPropagation();
              setDraft(props.nickname);
            }}
            className="btn-tactile cursor-pointer p-0.5 text-text-muted hover:text-text-strong"
          >
            <Pencil className="h-3 w-3" aria-hidden="true" />
          </button>
        </div>
      ) : (
        <div className="flex items-center gap-1" onClick={(e) => e.stopPropagation()}>
          <input
            type="text"
            aria-label="Nickname"
            className="h-7 min-w-0 flex-1 rounded border border-gold-400 bg-ink-800 px-1.5 text-xs text-text-strong"
            value={draft}
            autoFocus
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") save();
              if (e.key === "Escape") setDraft(null);
            }}
          />
          <button type="button" aria-label="Save nickname" onClick={save} className="cursor-pointer p-0.5 text-gold-400">
            <Check className="h-3.5 w-3.5" aria-hidden="true" />
          </button>
          <button
            type="button"
            aria-label="Cancel"
            onClick={() => setDraft(null)}
            className="cursor-pointer p-0.5 text-text-muted"
          >
            <X className="h-3.5 w-3.5" aria-hidden="true" />
          </button>
        </div>
      )}
      {realName && <p className="truncate text-[11px] text-text-muted">{realName}</p>}

      <div className="mt-1.5 flex flex-wrap items-center gap-1">
        {props.companion && <Chip tone="ok">Companion</Chip>}
        {props.debugging && <Chip tone="ok">Debugging</Chip>}
        {offline && <Chip>Offline</Chip>}
        {props.reconnecting && <Chip tone="warn">Reconnecting…</Chip>}
        {props.pairAgain && <Chip tone="bad">Pair again</Chip>}
        {props.foreignDebugger && <Chip tone="bad">Unknown debugger</Chip>}
        {[...new Set(props.running.map((r) => RUNNING_CHIP[r]))].map((label) => (
          <Chip key={label} tone="warn">
            {label}
          </Chip>
        ))}
        {!offline && <BatteryChip battery={props.battery} showUnknown />}
      </div>

      {action && (
        <button
          type="button"
          disabled={props.busy}
          onClick={(e) => {
            e.stopPropagation();
            action.run();
          }}
          className={`${action.stop ? STOP : BUTTON} mt-2 w-full`}
        >
          {action.stop ? (
            <Square className="h-3 w-3 fill-current" aria-hidden="true" />
          ) : action.reconnect ? (
            <RefreshCw className={`h-3 w-3 ${props.busy ? "animate-spin" : ""}`} aria-hidden="true" />
          ) : (
            <Play className="h-3 w-3 fill-current" aria-hidden="true" />
          )}
          {action.label}
        </button>
      )}
    </div>
  );
}
