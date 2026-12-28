import { useEffect, useState } from "react";
import { onFlexHomeState } from "@/lib/tauri";
import { phoneFlexSupport } from "@/services/phoneHubService";
import { usePhoneHubStore } from "@/stores/phoneHubStore";
import type { FlexSupport } from "@/types/phone";

/**
 * Whether Flex works on this phone; `null` when nothing is known. Asks again when the
 * Companion says something else and when a Flex start reaches AnyFlex.
 */
export function useFlexSupport(serial: string | null): FlexSupport | null {
  const sent = usePhoneHubStore((s) => (serial ? s.overviewsBySerial[serial]?.flex : null));
  const [asked, setAsked] = useState<{ serial: string; flex: FlexSupport | null } | null>(null);

  useEffect(() => {
    if (!serial) return;
    let live = true;
    const ask = () =>
      void phoneFlexSupport(serial)
        .then((flex) => live && setAsked({ serial, flex }))
        .catch(() => {});
    ask();
    const unlisten = onFlexHomeState((e) => e.payload.state === "ready" && ask());
    unlisten.catch(() => {});
    return () => {
      live = false;
      unlisten.then((off) => off()).catch(() => {});
    };
  }, [serial, sent]);

  return (asked && asked.serial === serial ? asked.flex : null) ?? sent ?? null;
}
