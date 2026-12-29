/** The buttons of a screen window that controls the phone (SPEC-45 §8): those of the user's
 * control bar that work through the phone helper. Recording, scroll speed and End call do not. */
import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  ArrowLeft,
  Bell,
  BellOff,
  Camera,
  Circle,
  Monitor,
  MonitorOff,
  Power,
  RotateCw,
  Square,
  Volume1,
  Volume2,
} from "lucide-react";
import { DND_ASKED_LINE, useCompanionDnd } from "@/components/phone/useCompanionDnd";
import { DEFAULT_CONTROL_CONFIG, loadControlConfig, type ControlConfig } from "@/lib/controlConfig";
import { controlBarGroups, DEFAULT_CONTROL_BAR_STATE, type ControlItemId } from "@/lib/controlBarModel";
import { KEYCODE } from "@/lib/keycodes";
import { phoneLinkSetDnd } from "@/lib/tauri";
import { cn } from "@/lib/utils";

const ICONS: Partial<Record<ControlItemId, typeof Bell>> = {
  back: ArrowLeft,
  home: Circle,
  recents: Square,
  volUp: Volume2,
  volDown: Volume1,
  power: Power,
  screenOff: MonitorOff,
  orientToggle: RotateCw,
  screenshot: Camera,
  notifications: Bell,
  dnd: BellOff,
};

/** The buttons that are one key of the phone. */
export const BAR_KEYS: Partial<Record<ControlItemId, number>> = {
  back: KEYCODE.BACK,
  home: KEYCODE.HOME,
  recents: KEYCODE.RECENTS,
  volUp: KEYCODE.VOLUME_UP,
  volDown: KEYCODE.VOLUME_DOWN,
  power: KEYCODE.POWER,
  screenshot: KEYCODE.SCREENSHOT,
};

export function ScreenBar({
  deviceId,
  screenOff,
  onPress,
  only,
  vertical,
}: {
  deviceId: string;
  screenOff: boolean;
  onPress: (id: ControlItemId) => void;
  /** What works in this window, when not all of it does. */
  only?: ControlItemId[];
  vertical?: boolean;
}) {
  const [config, setConfig] = useState<ControlConfig>(DEFAULT_CONTROL_CONFIG);
  const [note, setNote] = useState<string | null>(null);
  const serial = `companion-${deviceId}`;
  const dnd = useCompanionDnd(serial);

  useEffect(() => {
    loadControlConfig().then(setConfig).catch(() => {});
    // Without the app runtime there is nothing to listen to.
    const unlisten = listen<ControlConfig>("control-config", (e) => setConfig(e.payload)).catch(() => undefined);
    return () => void unlisten.then((un) => un?.());
  }, []);

  const model = controlBarGroups(config, "display", {
    ...DEFAULT_CONTROL_BAR_STATE,
    screenOff,
    dnd: dnd?.canSet ? dnd.on : null,
    showScroll: false,
  });
  // What has no icon here does not work this way, and is not shown.
  const items = [...model.groups.flatMap((g) => g.items), ...model.more].filter((i) => ICONS[i.id] && (only?.includes(i.id) ?? true));

  const press = (id: ControlItemId) => {
    if (id !== "dnd") return onPress(id);
    setNote(null);
    phoneLinkSetDnd(serial, !dnd?.on)
      .then((done) => done === "asked_on_phone" && setNote(DND_ASKED_LINE))
      .catch((e) => setNote(String(e)));
  };

  return (
    <div
      role="toolbar"
      aria-label="Phone controls"
      aria-orientation={vertical ? "vertical" : undefined}
      className={cn("flex items-center gap-0.5", vertical ? "flex-col py-1" : "flex-wrap justify-center px-2")}
    >
      {note && (
        <p role="status" className="basis-full text-center text-[11px] text-status-warning">
          {note}
        </p>
      )}
      {items.map((item) => {
        const Icon = item.id === "screenOff" && !item.pressed ? Monitor : ICONS[item.id]!;
        return (
          <button
            key={item.id}
            type="button"
            title={item.label}
            aria-label={item.label}
            aria-pressed={item.kind === "toggle" ? item.pressed : undefined}
            // The keyboard stays with the phone's screen.
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => press(item.id)}
            className={cn(
              "btn-tactile flex h-8 w-8 items-center justify-center rounded-lg cursor-pointer hover:bg-ink-800",
              item.pressed ? "text-gold-400" : "text-text-strong",
            )}
          >
            <Icon className="h-4 w-4" aria-hidden="true" />
          </button>
        );
      })}
    </div>
  );
}
