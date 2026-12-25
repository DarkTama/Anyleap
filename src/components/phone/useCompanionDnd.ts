import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { phoneLinkDnd, type CompanionDnd } from "@/lib/tauri";

const REFRESH_EVENTS = ["phone-link-dnd", "phone-link-status", "phone-link-changed"];

export const DND_ASKED_LINE =
  "Android only lets you turn this off on the phone. We sent it a notification that opens the setting.";
export const DND_ACCESS_LINE = "Allow notification access in AnyLeap on the phone first.";

/** The Do Not Disturb state the phone reports, or null without a Companion. */
export function useCompanionDnd(serial: string): CompanionDnd | null {
  const [state, setState] = useState<{ serial: string; dnd: CompanionDnd } | null>(null);
  // Only the newest reload for the phone now shown may write; an older or other answer is late.
  const newest = useRef(0);

  const reload = useCallback(async () => {
    const mine = ++newest.current;
    let next: CompanionDnd | null = null;
    try {
      next = (await phoneLinkDnd(serial)) ?? null;
    } catch {
      // Nothing to show without an answer.
    }
    if (mine === newest.current) setState(next && { serial, dnd: next });
  }, [serial]);

  useEffect(() => {
    void reload();
    let gone = false;
    const unlisten: Array<() => void> = [];
    for (const name of REFRESH_EVENTS) {
      // Without the app runtime there is nothing to listen to.
      listen(name, () => void reload())
        .then((un) => (gone ? un() : unlisten.push(un)))
        .catch(() => {});
    }
    return () => {
      gone = true;
      unlisten.forEach((un) => un());
    };
  }, [reload]);

  return state?.serial === serial ? state.dnd : null;
}
