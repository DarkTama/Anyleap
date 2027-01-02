import { useState } from "react";
import { flexHomeCopy, type FlexHomeButtonId } from "@/lib/flexHome";
import type { FlexHomeState } from "@/lib/types";

export interface FlexHomeNoticeProps {
  state: FlexHomeState;
  onChooseApp: () => void;
  onGetCompanion: () => void;
  onUseMirror: () => void;
}

/** The wait word in the title bar, or the reason strip above the viewport. */
export function FlexHomeNotice({
  state,
  onChooseApp,
  onGetCompanion,
  onUseMirror,
}: FlexHomeNoticeProps) {
  const [dismissed, setDismissed] = useState(false);
  const [seenState, setSeenState] = useState(state);
  if (state !== seenState) {
    setSeenState(state);
    setDismissed(false);
  }

  const copy = flexHomeCopy(state);
  if (!copy) return null;

  if (copy.kind === "opening") {
    return (
      <span
        role="status"
        className="ml-1 inline-flex min-w-0 items-center truncate rounded border border-gold-400/40 bg-ink-800 px-1.5 py-0.5 text-[10px] font-medium text-gold-400"
      >
        {copy.text}
      </span>
    );
  }

  if (dismissed) return null;

  const act = (id: FlexHomeButtonId) => {
    if (id === "chooseApp") onChooseApp();
    else if (id === "getCompanion") onGetCompanion();
    else onUseMirror();
  };

  return (
    <div
      role="alert"
      className="flex shrink-0 flex-wrap items-center gap-x-3 gap-y-1.5 border-b border-ink-700 bg-ink-900 px-3 py-2 text-xs"
    >
      <div className="min-w-0 flex-1 basis-56">
        {copy.title && (
          <div className="text-xs font-semibold text-text-strong">{copy.title}</div>
        )}
        <div className="break-words text-text-muted">{copy.text}</div>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        {copy.buttons.map((button) => (
          <button
            key={button.id}
            type="button"
            onClick={() => act(button.id)}
            className={`btn-tactile cursor-pointer rounded border px-2.5 py-1 text-xs font-semibold focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-gold-400 ${
              button.id === "chooseApp"
                ? "border-gold-400 bg-gold-400 text-ink-950 hover:border-gold-600 hover:bg-gold-600"
                : "border-ink-700 bg-ink-800 text-text-strong hover:border-text-muted"
            }`}
          >
            {button.label}
          </button>
        ))}
        <button
          type="button"
          aria-label="Dismiss"
          onClick={() => setDismissed(true)}
          className="btn-tactile cursor-pointer rounded border border-ink-700 bg-ink-800 px-2.5 py-1 text-xs text-text-muted hover:text-text-strong focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-gold-400"
        >
          Dismiss
        </button>
      </div>
    </div>
  );
}
