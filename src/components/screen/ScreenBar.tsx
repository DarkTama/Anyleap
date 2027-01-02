/** The buttons of a screen window that controls the phone (SPEC-45 §8): those of the user's
 * control bar that work through the phone helper. Screenshot and recording are made on this
 * PC from the window's picture. */
import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  ArrowLeft,
  Bell,
  BellOff,
  Camera,
  Circle,
  Disc,
  Monitor,
  MonitorOff,
  PhoneOff,
  Power,
  RotateCw,
  Square,
  Volume1,
  Volume2,
} from "lucide-react";
import { DND_ASKED_LINE, useCompanionDnd } from "@/components/phone/useCompanionDnd";
import { ScrollPopover } from "@/components/ScrollPopover";
import { DEFAULT_CONTROL_CONFIG, loadControlConfig, type ControlConfig } from "@/lib/controlConfig";
import { controlBarGroups, DEFAULT_CONTROL_BAR_STATE, type ControlItemId } from "@/lib/controlBarModel";
import type { DisplayMode } from "@/lib/modeSettings";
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
  record: Disc,
  notifications: Bell,
  dnd: BellOff,
  endCall: PhoneOff,
};

/** The buttons that are one key of the phone. */
export const BAR_KEYS: Partial<Record<ControlItemId, number>> = {
  back: KEYCODE.BACK,
  home: KEYCODE.HOME,
  recents: KEYCODE.RECENTS,
  volUp: KEYCODE.VOLUME_UP,
  volDown: KEYCODE.VOLUME_DOWN,
  power: KEYCODE.POWER,
  endCall: KEYCODE.ENDCALL,
};

export function ScreenBar({
  deviceId,
  screenOff,
  onPress,
  only,
  vertical,
  recording = false,
  onScreenshot,
  onRecord,
  displayMode = "mirror",
}: {
  deviceId: string;
  screenOff: boolean;
  onPress: (id: ControlItemId) => void;
  /** What works in this window, when not all of it does. */
  only?: ControlItemId[];
  vertical?: boolean;
  /** The PC is recording this window's picture right now. */
  recording?: boolean;
  /** Makes a PNG of the picture on this PC (no adb). */
  onScreenshot?: () => void;
  /** Starts or stops recording the picture on this PC. */
  onRecord?: () => void;
  /** Which mode's saved scroll settings the scroll popover edits. */
  displayMode?: DisplayMode;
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
    inCall: true,
    dnd: dnd?.canSet ? dnd.on : null,
    isRecording: recording,
    showScroll: true,
  });
  // What has no icon here does not work this way, and is not shown. The scroll item has its
  // own button and popover below.
  const items = [...model.groups.flatMap((g) => g.items), ...model.more].filter(
    (i) => (ICONS[i.id] || i.id === "scroll") && (only?.includes(i.id) ?? true),
  );

  const press = (id: ControlItemId) => {
    if (id === "screenshot" && onScreenshot) return onScreenshot();
    if (id === "record" && onRecord) return onRecord();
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
        if (item.id === "scroll") {
          return (
            <ScrollPopover
              key={item.id}
              serial={serial}
              mode={displayMode}
              side={vertical ? "left" : "right"}
            />
          );
        }
        const Icon = item.id === "screenOff" && !item.pressed ? Monitor : ICONS[item.id]!;
        const rec = item.id === "record" && recording;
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
              rec ? "text-status-danger" : item.pressed ? "text-gold-400" : "text-text-strong",
            )}
          >
            <span className="relative inline-flex items-center justify-center">
              <Icon className="h-4 w-4" aria-hidden="true" />
              {rec && (
                <span
                  aria-hidden="true"
                  className="absolute -right-1 -top-1 h-2 w-2 rounded-full bg-status-danger"
                />
              )}
            </span>
          </button>
        );
      })}
    </div>
  );
}
