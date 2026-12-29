/** Files dropped on a helper-backed screen window go to the phone over the Companion
 * (SPEC-35 Phase 4), with no adb on this PC. */
import { useEffect, useRef } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { phoneLinkCanSendFiles, phoneLinkSendFiles } from "@/lib/tauri";
import type { ScreenNoticeOptions } from "./ScreenNotice";

export function useScreenDrop(
  deviceId: string,
  notify: (text: string, options?: ScreenNoticeOptions) => void,
) {
  const note = useRef(notify);
  note.current = notify;

  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    const serial = `companion-${deviceId}`;
    try {
      void getCurrentWebview()
        .onDragDropEvent((event) => {
          if (cancelled || event.payload.type !== "drop") return;
          const paths = event.payload.paths ?? [];
          if (paths.length === 0) return;
          void (async () => {
            try {
              if (!(await phoneLinkCanSendFiles(serial))) {
                note.current("Sending files to the phone needs the Companion on the phone, connected.", {
                  tone: "error",
                });
                return;
              }
              const files = await phoneLinkSendFiles(serial, paths);
              const refused = files.filter((f) => f.refused).length;
              const sent = files.length - refused;
              const count = (n: number) => (n === 1 ? "1 file" : `${n} files`);
              if (refused > 0) {
                note.current(
                  `Sending ${count(sent)} of ${count(files.length)} to the phone. Folders are not sent.`,
                  { tone: "error" },
                );
              } else {
                note.current(`Sending ${count(sent)} to the phone.`);
              }
            } catch (e) {
              note.current(String(e), { tone: "error" });
            }
          })();
        })
        .then((fn) => {
          if (cancelled) fn();
          else unlisten = fn;
        })
        .catch(() => {});
    } catch {
      // Outside Tauri there is no webview to drop on.
    }
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [deviceId]);
}
