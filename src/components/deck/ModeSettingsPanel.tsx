/** The settings of Mirror and Flex that sit on the Devices page; each writes its own mode. */
import { useId } from "react";
import { getSystemResolution, resetDeviceDisplay } from "@/lib/tauri";
import { editMode } from "@/lib/modeActions";
import { useAppStore } from "@/store/useAppStore";
import { DpiVisualizer } from "./DpiVisualizer";
import { BUTTON, HEADING } from "./ui";

function Toggle({
  title,
  hint,
  checked,
  onChange,
}: {
  title: string;
  hint: string;
  checked: boolean;
  onChange: (v: boolean) => void;
}) {
  const id = useId();
  return (
    <div className="flex items-center justify-between gap-3 rounded-xl border border-ink-700 bg-ink-900 p-3">
      <div>
        <span id={`${id}-label`} className="text-xs font-semibold text-text-strong">
          {title}
        </span>
        <p id={`${id}-hint`} className="mt-0.5 text-[11px] text-text-muted">
          {hint}
        </p>
      </div>
      <button
        type="button"
        role="switch"
        aria-checked={checked}
        aria-labelledby={`${id}-label`}
        aria-describedby={`${id}-hint`}
        onClick={() => onChange(!checked)}
        className={`btn-tactile relative inline-flex h-4.5 w-8 shrink-0 cursor-pointer rounded-full border-2 border-transparent ${
          checked ? "bg-gold-400" : "bg-ink-700"
        }`}
      >
        <span
          className={`pointer-events-none inline-block h-3.5 w-3.5 rounded-full transition-transform duration-150 ease-out ${
            checked ? "translate-x-3.5 bg-ink-950" : "translate-x-0 bg-text-muted"
          }`}
        />
      </button>
    </div>
  );
}

const GRID = "grid grid-cols-[repeat(auto-fit,minmax(13rem,1fr))] gap-3";

function FlexSettings({ adbSerial }: { adbSerial: string | null }) {
  const flex = useAppStore((s) => s.modeDefaults.flex);
  const setError = useAppStore((s) => s.setError);
  const raw = flex.flexDisplaySize || "";
  const dpi = Number.parseInt(raw.match(/\/(\d+)/)?.[1] ?? "160", 10);

  const setDpi = (next: number) => {
    const size = raw.split("/")[0] || "1920x1080";
    editMode("flex", { flexDisplaySize: `${size}/${next}` });
  };
  const matchPc = async () => {
    try {
      const [w, h] = await getSystemResolution();
      editMode("flex", { flexDisplaySize: `${w}x${h}/${dpi}` });
    } catch (e) {
      setError(String(e));
    }
  };

  return (
    <section className="space-y-3" aria-label="Flex settings">
      <div className="flex flex-wrap items-center gap-2">
        <h3 className={`flex-1 ${HEADING}`}>Flex settings</h3>
        {adbSerial && (
          <button
            type="button"
            className={BUTTON}
            onClick={() => void resetDeviceDisplay(adbSerial).catch((e) => setError(String(e)))}
          >
            Reset Density
          </button>
        )}
        <button type="button" className={BUTTON} onClick={() => void matchPc()}>
          Match PC Resolution
        </button>
      </div>
      <DpiVisualizer dpi={dpi} onChange={setDpi} />
      <div className={GRID}>
        <Toggle
          title="Hide Android taskbar"
          hint="Removes the bottom bar for the full desktop area."
          checked={flex.hideVirtualTaskbar ?? false}
          onChange={(v) => editMode("flex", { hideVirtualTaskbar: v })}
        />
        <Toggle
          title="Turn phone screen off"
          hint="Saves battery and protects the display."
          checked={flex.turnScreenOff}
          onChange={(v) => editMode("flex", { turnScreenOff: v })}
        />
      </div>
    </section>
  );
}

function MirrorSettings() {
  const mirror = useAppStore((s) => s.modeDefaults.mirror);
  return (
    <section className="space-y-3" aria-label="Mirror settings">
      <h3 className={HEADING}>Mirror settings</h3>
      <div className={GRID}>
        <Toggle
          title="Show touches"
          hint="Draws touch points on the phone's screen."
          checked={mirror.showTouches}
          onChange={(v) => editMode("mirror", { showTouches: v })}
        />
        <Toggle
          title="Turn phone screen off"
          hint="Keeps the phone dark while mirroring."
          checked={mirror.turnScreenOff}
          onChange={(v) => editMode("mirror", { turnScreenOff: v })}
        />
      </div>
    </section>
  );
}

export function ModeSettingsPanel({
  mode,
  adbSerial,
}: {
  mode: "mirror" | "flex";
  adbSerial: string | null;
}) {
  return mode === "flex" ? <FlexSettings adbSerial={adbSerial} /> : <MirrorSettings />;
}
