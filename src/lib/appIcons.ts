/**
 * Icons come one by one, at most `limit` at a time. Only a real icon is kept for this run: a miss
 * (or an error, or a Companion that is not connected yet) is asked again on the next call. The
 * PC remembers the apps that have no icon.
 */
export function createIconLoader(
  fetchIcon: (serial: string, pkg: string) => Promise<string | null>,
  limit = 2,
) {
  const done = new Map<string, string>();
  const waiting = new Map<string, Promise<string | null>>();
  const queue: Array<() => void> = [];
  let running = 0;

  const pump = () => {
    while (running < limit && queue.length > 0) queue.shift()!();
  };

  return {
    cached: (serial: string, pkg: string): string | undefined => done.get(`${serial}\n${pkg}`),
    load(serial: string, pkg: string): Promise<string | null> {
      const key = `${serial}\n${pkg}`;
      const kept = done.get(key);
      if (kept !== undefined) return Promise.resolve(kept);
      const known = waiting.get(key);
      if (known) return known;
      const p = new Promise<string | null>((resolve) => {
        queue.push(() => {
          running++;
          fetchIcon(serial, pkg)
            .catch(() => null)
            .then((icon) => {
              if (icon) done.set(key, icon);
              waiting.delete(key);
              running--;
              resolve(icon);
              pump();
            });
        });
      });
      waiting.set(key, p);
      pump();
      return p;
    },
  };
}

/** Opening an app needs adb; a Companion-only phone shows the reason instead (mockup section 7). */
export const NO_ADB_OPEN = "Open in Flex needs debugging: connect the phone with adb";
export const COMPANION_NAMES_NOTE = "Names and icons come from the Companion, also without adb.";
export const isCompanionOnly = (serial: string) => serial.startsWith("companion-");
