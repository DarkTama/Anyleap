/** SPEC-49: Linked PC opt-in to show the Main PC as a Windows output device. */
export function WindowsOutputToggle({
  checked,
  sarReady,
  onChange,
}: {
  checked: boolean;
  sarReady: boolean;
  onChange: (value: boolean) => void;
}) {
  return (
    <div className="space-y-1">
      <label
        className={`flex items-center gap-2 ${
          sarReady ? "cursor-pointer" : "cursor-not-allowed text-text-muted opacity-70"
        }`}
      >
        <input
          type="checkbox"
          aria-label="Show Main PC as a Windows output device"
          checked={checked}
          disabled={!sarReady}
          onChange={(e) => onChange(e.target.checked)}
          className="accent-gold-400"
        />
        <span className={sarReady ? "font-medium text-text-strong" : "font-medium text-text-muted"}>
          Show Main PC as a Windows output device
        </span>
      </label>
      <p className="text-[11px] text-text-muted">
        {sarReady
          ? "Pick the Main PC in Windows Sound or Volume Mixer to send apps there while the audio bridge runs."
          : "Installing the optional Synchronous Audio Router driver enables a dedicated Windows output device."}
      </p>
    </div>
  );
}
