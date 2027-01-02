/** Loads the saved per-mode settings into a screen window's store and follows changes
 * made in the main window, so scroll settings and the scroll popover agree. */
import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { loadModeDefaults } from "@/lib/persist";
import type { ModeDefaultsV2 } from "@/lib/modeSettings";
import { useAppStore } from "@/store/useAppStore";

export function useModeDefaults(): void {
  useEffect(() => {
    let alive = true;
    loadModeDefaults()
      .then((m) => {
        if (alive) useAppStore.getState().setModeDefaults(m.modeDefaults, m.notice);
      })
      .catch(() => {});
    const un = listen<ModeDefaultsV2>("mode-defaults", (e) => {
      if (e.payload) useAppStore.getState().setModeDefaults(e.payload);
    }).catch(() => undefined);
    return () => {
      alive = false;
      void un.then((f) => f?.());
    };
  }, []);
}
