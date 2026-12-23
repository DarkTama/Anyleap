/** Icons come one by one, at most `limit` at a time, and are kept for this run (also a miss). */
export function createIconLoader(
  fetchIcon: (serial: string, pkg: string) => Promise<string | null>,
  limit = 2,
) {
  const done = new Map<string, string | null>();
  const waiting = new Map<string, Promise<string | null>>();
  const queue: Array<() => void> = [];
  let running = 0;

  const pump = () => {
    while (running < limit && queue.length > 0) queue.shift()!();
  };

  return {
    cached: (serial: string, pkg: string) => done.get(`${serial}\n${pkg}`),
    load(serial: string, pkg: string): Promise<string | null> {
      const key = `${serial}\n${pkg}`;
      if (done.has(key)) return Promise.resolve(done.get(key) ?? null);
      const known = waiting.get(key);
      if (known) return known;
      const p = new Promise<string | null>((resolve) => {
        queue.push(() => {
          running++;
          fetchIcon(serial, pkg)
            .catch(() => null)
            .then((icon) => {
              done.set(key, icon);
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
