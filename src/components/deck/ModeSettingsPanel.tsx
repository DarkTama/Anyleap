/** A compact summary of Mirror or Flex settings on the Devices page. The controls themselves
 * live once, in Settings > Phone mirroring; More settings opens that tab. */
import { openPhoneMirroringSettings } from "@/lib/modeActions";
import { QUALITY_LABELS, deriveQuality, type ModeSettings } from "@/lib/modeSettings";
import { resetDeviceDisplay } from "@/lib/tauri";
import { useAppStore } from "@/store/useAppStore";
import { BUTTON, CARD, HEADING, NOTE } from "./ui";

function scrollSummary(s: ModeSettings): string {
  const style = s.scroll.style === "paged" ? "Paged (short videos)" : "Smooth (reading)";
  if (s.scroll.style === "paged") return style;
  const speed = s.scroll.speed === "auto" ? "Auto" : `${s.scroll.speed}x`;
  return `${style} · ${speed}`;
}

function Row({ label, value }: { label: string; value: string }) {
  return (
    <div className="flex items-baseline justify-between gap-3">
      <dt className={NOTE}>{label}</dt>
      <dd className="text-right text-[11px] font-medium text-text-strong">{value}</dd>
    </div>
  );
}

const GRID = "grid grid-cols-[repeat(auto-fit,minmax(13rem,1fr))] gap-x-6 gap-y-1";

function FlexSummary({ s, adbSerial }: { s: ModeSettings; adbSerial: string | null }) {
  const setError = useAppStore((st) => st.setError);
  const flexHome = s.flexHome ?? "anyflex";
  return (
    <section className="space-y-3" aria-label="Flex settings">
      <div className="flex flex-wrap items-center gap-2">
        <h3 className={`flex-1 ${HEADING}`}>Flex settings</h3>
        {adbSerial && (
          <button
            type="button"
            className={BUTTON}
            onClick={() => void resetDeviceDisplay(adbSerial).catch((e) => setError(String(e)))}
          >
            Reset Density
          </button>
        )}
        <button
          type="button"
          className={BUTTON}
          onClick={() => openPhoneMirroringSettings("flex")}
        >
          More settings
        </button>
      </div>
      <dl className={`${CARD} ${GRID}`}>
        <Row label="Virtual display size" value={s.flexDisplaySize || "Automatic"} />
        <Row label="Flex home" value={flexHome === "phone" ? "Phone's own home" : "AnyFlex"} />
        <Row label="Hide Android taskbar" value={s.hideVirtualTaskbar ? "On" : "Off"} />
        <Row
          label="Keep Flex on when the phone is locked"
          value={s.keepFlexOn === false ? "Off" : "On"}
        />
        <Row label="Show taskbar" value={s.showTaskbar === false ? "Off" : "On"} />
        <Row label="Scrolling" value={scrollSummary(s)} />
      </dl>
      <p className={NOTE}>Change these in Settings &gt; Phone mirroring.</p>
    </section>
  );
}

function MirrorSummary({ s }: { s: ModeSettings }) {
  const quality = deriveQuality(s);
  return (
    <section className="space-y-3" aria-label="Mirror settings">
      <div className="flex flex-wrap items-center gap-2">
        <h3 className={`flex-1 ${HEADING}`}>Mirror settings</h3>
        <button
          type="button"
          className={BUTTON}
          onClick={() => openPhoneMirroringSettings("mirror")}
        >
          More settings
        </button>
      </div>
      <dl className={`${CARD} ${GRID}`}>
        <Row label="Quality" value={QUALITY_LABELS[quality]} />
        <Row label="Play phone audio on this PC" value={s.noAudio ? "Off" : "On"} />
        <Row label="Allow control from this PC" value={s.noControl ? "Off" : "On"} />
        <Row label="Show touches" value={s.showTouches ? "On" : "Off"} />
        <Row label="Turn phone screen off" value={s.turnScreenOff ? "On" : "Off"} />
        <Row label="Scrolling" value={scrollSummary(s)} />
      </dl>
      <p className={NOTE}>Change these in Settings &gt; Phone mirroring.</p>
    </section>
  );
}

export function ModeSettingsPanel({
  mode,
  adbSerial,
}: {
  mode: "mirror" | "flex";
  adbSerial: string | null;
}) {
  const s = useAppStore((st) => st.modeDefaults[mode]);
  return mode === "flex" ? (
    <FlexSummary s={s} adbSerial={adbSerial} />
  ) : (
    <MirrorSummary s={s} />
  );
}
