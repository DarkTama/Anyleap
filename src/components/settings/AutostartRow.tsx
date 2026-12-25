import { useEffect, useState } from "react";
import { autostartSet, autostartState, type AutostartState } from "@/lib/tauri";
import { entry } from "./registry";
import { SwitchRow } from "./SwitchRow";

/** Read from the registry each time it is shown; nothing is kept in the app's settings. */
export function AutostartRow() {
  const [state, setState] = useState<AutostartState>({ enabled: false, disabledByWindows: false });
  const [error, setError] = useState<string | null>(null);
  const { label, helper } = entry("M-30");

  useEffect(() => {
    autostartState()
      .then(setState)
      .catch((e) => setError(String(e)));
  }, []);

  const change = (on: boolean) => {
    setError(null);
    autostartSet(on)
      .then(setState)
      .catch((e) => setError(String(e)));
  };

  return (
    <div>
      <SwitchRow
        label={label}
        hint={state.disabledByWindows ? "Turned off in Windows Startup apps" : helper}
        checked={state.enabled && !state.disabledByWindows}
        onChange={change}
      />
      {error && (
        <p role="alert" className="text-[11px] text-status-danger">
          {error}
        </p>
      )}
    </div>
  );
}
