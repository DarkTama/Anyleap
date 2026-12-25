import { useEffect, useRef } from "react";

/**
 * Calls `onNewDay` when the local date changes while the component is mounted, which also
 * covers week and month changes. A sleeping computer fires timers late or not at once, so
 * the date is checked again when the window is shown or focused.
 */
export function useDayRollover(onNewDay: () => void): void {
  const callback = useRef(onNewDay);
  callback.current = onNewDay;

  useEffect(() => {
    let day = new Date().toDateString();
    let timer: ReturnType<typeof setTimeout>;
    const check = () => {
      const today = new Date().toDateString();
      if (today === day) return;
      day = today;
      callback.current();
    };
    // Aimed at the next local midnight; one that fires a moment early arms for it again.
    const arm = () => {
      clearTimeout(timer);
      const now = new Date();
      const next = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1);
      timer = setTimeout(() => {
        check();
        arm();
      }, next.getTime() - now.getTime());
    };
    const wake = () => {
      check();
      arm();
    };
    arm();
    document.addEventListener("visibilitychange", wake);
    window.addEventListener("focus", wake);
    return () => {
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", wake);
      window.removeEventListener("focus", wake);
    };
  }, []);
}
