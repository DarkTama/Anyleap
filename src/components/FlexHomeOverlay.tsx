import { flexHomeCopy, type FlexHomeButtonId } from "@/lib/flexHome";
import type { FlexHomeState } from "@/lib/types";

export interface FlexHomeOverlayProps {
  state: FlexHomeState;
  onChooseApp: () => void;
  onGetCompanion: () => void;
  onUseMirror: () => void;
}

/** Overlay of the Flex window: the wait word, or why the display is empty. */
export function FlexHomeOverlay({
  state,
  onChooseApp,
  onGetCompanion,
  onUseMirror,
}: FlexHomeOverlayProps) {
  const copy = flexHomeCopy(state);
  if (!copy) return null;

  if (copy.kind === "opening") {
    return (
      <div
        role="status"
        className="pointer-events-none absolute inset-0 z-10 flex items-center justify-center"
      >
        <div className="rounded-lg border border-ink-700 bg-ink-900 px-3.5 py-2 text-xs font-medium text-gold-400 shadow-elevated">
          {copy.text}
        </div>
      </div>
    );
  }

  const act = (id: FlexHomeButtonId) => {
    if (id === "chooseApp") onChooseApp();
    else if (id === "getCompanion") onGetCompanion();
    else onUseMirror();
  };

  return (
    <div
      role="alert"
      className="absolute inset-0 z-20 flex items-center justify-center bg-ink-950/70 p-4"
    >
      <section className="max-w-sm rounded-xl border border-ink-700 bg-ink-900 p-4 shadow-elevated">
        {copy.title && <h2 className="text-sm font-semibold text-text-strong">{copy.title}</h2>}
        <p className="mt-1 text-xs leading-snug text-text-muted">{copy.text}</p>
        <div className="mt-3 flex flex-wrap gap-2">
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
        </div>
      </section>
    </div>
  );
}
