import { useEffect, type RefObject } from "react";
import { setMirrorOverlayHole, type OverlayHoleRect } from "@/lib/tauri";

/** Convert an element's viewport CSS rect into host-client physical pixels. */
export function measurePhysicalOverlayRect(
  el: HTMLElement,
  dpr = typeof window !== "undefined" ? window.devicePixelRatio || 1 : 1,
): OverlayHoleRect | null {
  const r = el.getBoundingClientRect();
  if (r.width <= 0 || r.height <= 0) return null;
  const scale = Number.isFinite(dpr) && dpr > 0 ? dpr : 1;
  const left = Math.floor(r.left * scale);
  const top = Math.floor(r.top * scale);
  const right = Math.ceil(r.right * scale);
  const bottom = Math.ceil(r.bottom * scale);
  const width = Math.max(0, right - left);
  const height = Math.max(0, bottom - top);
  if (width <= 0 || height <= 0) return null;
  return { x: left, y: top, width, height };
}

function sendOverlayHole(rect: OverlayHoleRect | null) {
  try {
    void Promise.resolve(setMirrorOverlayHole?.(rect)).catch(() => {});
  } catch {
    // Ignore when invoked outside a Tauri runtime (e.g. unit tests without IPC mock).
  }
}

/**
 * Clips the embedded scrcpy child HWND around `panelRef` while `open` is true so
 * webview popovers remain visible and clickable over the native video surface.
 * Restores the full child region (`null`) on close or unmount. No-ops outside an
 * embedded mirror window (main window, floating control bar).
 */
export function useMirrorOverlayHole(
  panelRef: RefObject<HTMLElement | null>,
  open: boolean,
) {
  useEffect(() => {
    if (!open) return;
    const el = panelRef.current;
    if (!el) return;

    let lastKey = "";
    const sync = () => {
      const rect = measurePhysicalOverlayRect(el);
      if (!rect) return;
      const key = `${rect.x},${rect.y},${rect.width},${rect.height}`;
      if (key === lastKey) return;
      lastKey = key;
      sendOverlayHole(rect);
    };

    sync();

    const ro =
      typeof ResizeObserver !== "undefined"
        ? new ResizeObserver(() => sync())
        : null;
    ro?.observe(el);

    const onResize = () => sync();
    const onTransitionEnd = () => sync();
    window.addEventListener("resize", onResize);
    el.addEventListener("transitionend", onTransitionEnd);

    return () => {
      ro?.disconnect();
      window.removeEventListener("resize", onResize);
      el.removeEventListener("transitionend", onTransitionEnd);
      sendOverlayHole(null);
    };
  }, [panelRef, open]);
}
