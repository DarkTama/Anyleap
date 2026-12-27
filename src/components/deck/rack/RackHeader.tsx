interface RackHeaderProps {
  deviceCount: number;
}

/** Header bar of the phone list. */
export function RackHeader({ deviceCount }: RackHeaderProps) {
  return (
    <div className="flex items-center gap-2 border-b border-ink-700 bg-ink-900 px-3 py-2.5">
      <h2 className="text-xs font-semibold text-text-strong">Phones</h2>
      <span className="rounded border border-ink-700 bg-ink-800 px-1.5 py-0.5 font-mono text-[11px] text-text">
        {deviceCount}
      </span>
    </div>
  );
}
