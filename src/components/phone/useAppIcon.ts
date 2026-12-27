import { createContext, useEffect, useRef, useState } from "react";
import { createIconLoader } from "@/lib/appIcons";
import { phoneAppIcon } from "@/services/phoneHubService";

/** One loader and one cache for every view that shows an app. */
export const appIcons = createIconLoader(async (s, p) => phoneAppIcon(s, p));

/** The phone whose icons may be asked for; none in offline views. */
export const IconSerial = createContext<string | undefined>(undefined);

/** The icon of an app, asked for only once `box` is in view. A miss is asked again when
 *  `retry` changes or the element is mounted anew, not on a render. */
export function useAppIcon(serial: string | undefined, pkg: string, retry = 0) {
  const box = useRef<HTMLSpanElement>(null);
  const [, setArrived] = useState(0);
  const src = serial ? appIcons.cached(serial, pkg) : undefined;
  useEffect(() => {
    // Rows added by hand name no installed app.
    if (!serial || src || pkg === "anyleap.manual") return;
    let gone = false;
    const ask = () =>
      void appIcons.load(serial, pkg).then((i) => !gone && i && setArrived((n) => n + 1));
    if (typeof IntersectionObserver === "undefined" || !box.current) {
      ask();
      return () => {
        gone = true;
      };
    }
    const seen = new IntersectionObserver((e) => {
      if (e.some((x) => x.isIntersecting)) {
        seen.disconnect();
        ask();
      }
    });
    seen.observe(box.current);
    return () => {
      gone = true;
      seen.disconnect();
    };
  }, [serial, pkg, src, retry]);
  return { box, src };
}
