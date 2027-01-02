/** One card for each thing that can start now (SPEC-44 §4). */
import { useEffect, useState, type ReactNode } from "react";
import { Headphones, Mic, Monitor, MonitorSmartphone, ScanEye, Settings2, Video, Volume2 } from "lucide-react";
import { useAudioOnly, usePhoneSound } from "@/components/phone/useAudioOnly";
import { useFlexSupport } from "@/components/phone/useFlexSupport";
import { usePcSound } from "@/components/phone/usePcSound";
import { usePhoneMic } from "@/components/phone/usePhoneMic";
import { usePhoneAudioLevel } from "@/components/phone/usePhoneAudioLevel";
import { soundAndroidNote, type CardId, type Offer, type PhoneOffers, type RunningSession } from "@/lib/deviceOffers";
import { flexLinkOpen, getSarStatus, screenOpen } from "@/lib/tauri";
import { useAppStore } from "@/store/useAppStore";
import { RUNNING_LABEL } from "./PhoneHeader";
import { AudioLevelMeter } from "./AudioLevelMeter";
import { BUTTON, CARD, HEADING, NOTE, PRIMARY, STOP } from "./ui";

const CARDS: Record<CardId, { title: string; text: string; icon: typeof Monitor }> = {
  mirror: { title: "Mirror", text: "See and control the phone with mouse and keyboard.", icon: MonitorSmartphone },
  flex: { title: "Flex", text: "Phone apps in their own desktop on this PC.", icon: Monitor },
  screen: { title: "Show screen", text: "See the phone's screen. View only, you allow it on the phone.", icon: ScanEye },
  camera: { title: "Camera", text: "Use the phone as this PC's webcam.", icon: Video },
  audio: { title: "Audio only", text: "Play the phone's sound on this PC.", icon: Headphones },
  mic: { title: "Phone microphone", text: "Use the phone's microphone on this PC.", icon: Mic },
  pcSound: { title: "PC sound on this phone", text: "Play this PC's sound on the phone.", icon: Volume2 },
};

/** Where the phone's microphone plays (SPEC-51). */
const MIC_OUTPUT_NOTE =
  "The default output plays on this PC. Pick a virtual audio cable to use the phone as a microphone in other apps.";

/** Mirror without `adb` (SPEC-45): what it does, and what a user of Mirror would miss. */
const LINK_MIRROR =
  "See and control the phone with mouse and keyboard, without debugging. No recording this way.";

/** Flex without `adb` (SPEC-45): the same for Flex. */
const LINK_FLEX = "Phone apps in their own desktop on this PC, without debugging. No sound and no recording this way.";

interface ReadyCardsProps {
  offers: PhoneOffers;
  running: RunningSession[];
  adbSerial: string | null;
  companionId?: string;
  /** The phone's Android version from the Overview, for the sound notes of SPEC-50. */
  androidVersion?: string | null;
  /** The phone's name, for the Windows output device note (SPEC-49). */
  phoneName?: string;
  openPanel: "mirror" | "flex" | "camera" | null;
  /** A launch is on its way: no second one. */
  busy: boolean;
  onStart: (mode: "mirror" | "flex") => void;
  onStop: (session: RunningSession) => void;
  onPanel: (panel: "mirror" | "flex" | "camera" | null) => void;
}

export function ReadyCards(props: ReadyCardsProps) {
  const { offers, running, openPanel, companionId, onPanel } = props;
  const [error, setError] = useState<string | null>(null);
  const [sar, setSar] = useState({ installed: false, accessible: false });
  useEffect(() => {
    let alive = true;
    void getSarStatus()
      .then((s) => {
        if (alive) setSar(s);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);
  const sarReady = sar.installed && sar.accessible;
  const phoneLabel = props.phoneName?.trim() || "the phone";
  const audio = useAudioOnly(props.adbSerial ?? "", setError);
  const linkedAudio = usePhoneSound(companionId ?? "", setError);
  const flex = useFlexSupport(props.adbSerial);
  const pcSound = usePcSound(companionId, setError, sarReady ? "virtual" : "all_pc");
  const mic = usePhoneMic(companionId ?? "", setError);
  const micLevels = usePhoneAudioLevel(companionId ?? "", "mic", mic.state === "live");
  const soundLive = !offers.adb && linkedAudio.state === "live";
  const soundLevels = usePhoneAudioLevel(companionId ?? "", "sound", soundLive);
  const audioNote = !offers.adb ? soundAndroidNote(props.androidVersion) : null;

  const openWindow = (open: (deviceId: string) => Promise<void>) => {
    setError(null);
    open(companionId!).catch((e) => setError(String(e)));
  };
  const showScreen = () => {
    setError(null);
    // Sound follows the Mirror mode's stored setting (SPEC-50).
    const sound = !useAppStore.getState().modeDefaults.mirror.noAudio;
    screenOpen(companionId!, sound).catch((e) => setError(String(e)));
  };
  const startLinkFlex = () => {
    useAppStore.getState().setCurrentMode("flex");
    openWindow(flexLinkOpen);
  };

  const actions = ({ id, link, state }: Offer, look: string): ReactNode => {
    const session = running.find((r) => r.kind === id);
    const stop = session && (
      <button
        type="button"
        className={STOP}
        aria-label={`Stop ${RUNNING_LABEL[session.kind]}`}
        onClick={() => props.onStop(session)}
      >
        Stop
      </button>
    );
    const start = (label: string, name: string, onClick: () => void, disabled = false) =>
      stop || (
        <button type="button" className={look} aria-label={name} disabled={disabled} onClick={onClick}>
          {label}
        </button>
      );
    const panel = (kind: "mirror" | "flex", name: string) => (
      <button
        type="button"
        className={BUTTON}
        aria-label={name}
        aria-expanded={openPanel === kind}
        onClick={() => onPanel(openPanel === kind ? null : kind)}
      >
        <Settings2 className="h-3.5 w-3.5" aria-hidden="true" />
        Settings
      </button>
    );

    if (state === "missing") return null;
    // Through the phone helper, each in its own window. Mirror has nothing to set here.
    if (link && id === "flex") {
      return (
        <>
          {start("Start Flex", "Start Flex", startLinkFlex)}
          {panel("flex", "Flex settings")}
        </>
      );
    }
    if (link) return start("Start Mirror", "Start Mirror", showScreen);

    switch (id) {
      case "mirror":
      case "flex": {
        // Flex is never locked: Android's word is shown, the start stays.
        const label = id === "flex" && flex === "unsupported" ? "Try anyway" : `Start ${CARDS[id].title}`;
        return (
          <>
            {start(label, label, () => props.onStart(id), props.busy)}
            {panel(id, `${CARDS[id].title} settings`)}
          </>
        );
      }
      case "screen":
        return start("Show screen", "Show screen", showScreen);
      case "camera":
        return (
          <>
            {stop}
            <button
              type="button"
              className={stop ? BUTTON : look}
              aria-label="Camera settings and preview"
              aria-expanded={openPanel === "camera"}
              onClick={() => onPanel(openPanel === "camera" ? null : "camera")}
            >
              {openPanel === "camera" ? "Close Camera" : "Open Camera"}
            </button>
          </>
        );
      case "audio": {
        // Companion only: the phone's sound through the helper (SPEC-50).
        const on = offers.adb ? audio.playing : linkedAudio.active;
        const busy = offers.adb ? audio.busy : linkedAudio.busy;
        const toggle = () => {
          setError(null);
          void (offers.adb ? audio.toggle() : linkedAudio.toggle());
        };
        return on || session ? (
          <button
            type="button"
            className={STOP}
            aria-label="Stop Audio only"
            disabled={busy}
            onClick={toggle}
          >
            Stop audio
          </button>
        ) : (
          <button
            type="button"
            className={look}
            aria-label="Start Audio"
            disabled={busy}
            onClick={toggle}
          >
            Start Audio
          </button>
        );
      }
      case "mic":
        return mic.active ? (
          <button
            type="button"
            className={STOP}
            aria-label="Stop phone microphone"
            disabled={mic.busy}
            onClick={() => void mic.toggle()}
          >
            Stop
          </button>
        ) : (
          <button
            type="button"
            className={look}
            aria-label="Start phone microphone"
            disabled={mic.busy}
            onClick={() => void mic.toggle()}
          >
            Start
          </button>
        );
      case "pcSound":
        return pcSound.active ? (
          <button
            type="button"
            className={STOP}
            aria-label="Stop PC sound on this phone"
            disabled={pcSound.busy}
            onClick={() => void pcSound.toggle()}
          >
            Stop
          </button>
        ) : (
          <button
            type="button"
            className={look}
            aria-label="Start PC sound on this phone"
            disabled={pcSound.busy}
            onClick={() => void pcSound.toggle()}
          >
            Start
          </button>
        );
    }
  };

  return (
    <section className="space-y-2" aria-label="Ready to use">
      <h3 className={HEADING}>Ready to use</h3>
      {offers.ready.some((c) => c.state === "connect") && (
        <p className={NOTE}>Mirror and Flex connect to the phone first.</p>
      )}
      {error && (
        <p role="alert" className="text-xs text-status-danger">
          {error}
        </p>
      )}
      <div className="grid grid-cols-[repeat(auto-fit,minmax(12rem,1fr))] gap-2.5">
        {offers.ready.map((offer, index) => {
          const { id, state, link, note } = offer;
          const { title, text, icon: Icon } = CARDS[id];
          return (
            <article key={id} aria-label={title} className={`${CARD} flex flex-col gap-2`}>
              <h4 className={`flex items-center gap-2 ${HEADING}`}>
                <Icon className="h-4 w-4 text-mist-300" aria-hidden="true" />
                {title}
              </h4>
              <p className={`flex-1 ${NOTE}`}>
                {link
                  ? id === "flex"
                    ? LINK_FLEX
                    : LINK_MIRROR
                  : id === "camera" && !offers.adb
                    ? `${text} You allow it on the phone.`
                    : text}
              </p>
              {note && <p className="text-[11px] font-medium text-status-warning">{note}</p>}
              {id === "audio" && !offers.adb && audioNote && <p className={NOTE}>{audioNote}</p>}
              {id === "audio" && !offers.adb && linkedAudio.why && linkedAudio.state === "ended" && (
                <p className="text-[11px] font-medium text-status-warning">{linkedAudio.why}</p>
              )}
              {id === "audio" && soundLive && <AudioLevelMeter levels={soundLevels} />}
              {id === "mic" && state !== "update" && (
                <>
                  <label className="flex items-center gap-2 text-[11px] text-text-muted">
                    <span>Output</span>
                    <select
                      aria-label="Phone microphone output"
                      className="min-w-0 flex-1 rounded border border-ink-700 bg-ink-900 px-1 py-0.5 text-[11px] text-text"
                      value={mic.selectedOutput}
                      disabled={mic.active}
                      onChange={(e) => mic.setSelectedOutput(e.target.value)}
                    >
                      <option value="">Default output</option>
                      {mic.outputs.map((o) => (
                        <option key={o.id} value={o.id}>
                          {o.name}
                          {o.isDefault ? " (default)" : ""}
                        </option>
                      ))}
                    </select>
                  </label>
                  <p className={NOTE}>{mic.active ? "Stop to change the output." : MIC_OUTPUT_NOTE}</p>
                  {mic.state === "live" && <AudioLevelMeter levels={micLevels} />}
                  {mic.state === "asking" && <p className={NOTE}>Waiting for Allow on the phone.</p>}
                  {mic.state === "lost" && <p className={NOTE}>Connection lost. Reconnecting...</p>}
                  {mic.state === "ended" && mic.why && (
                    <p
                      className={
                        mic.why === "Stopped on the phone."
                          ? NOTE
                          : "text-[11px] font-medium text-status-warning"
                      }
                    >
                      {mic.why}
                    </p>
                  )}
                </>
              )}
              {id === "flex" && flex === "supported" && (
                <p className={NOTE}>Should work on this phone. Not tried yet.</p>
              )}
              {id === "flex" && flex === "unsupported" && (
                <p className="text-[11px] font-medium text-status-warning">
                  This phone does not allow apps on a second screen, which Flex needs.
                </p>
              )}
              {id === "pcSound" && state !== "update" && (
                <>
                  {sarReady && (
                    <>
                      <label className="flex items-center gap-2 text-[11px] text-text-muted">
                        <span>Output</span>
                        <select
                          aria-label="PC sound output mode"
                          className="min-w-0 flex-1 rounded border border-ink-700 bg-ink-900 px-1 py-0.5 text-[11px] text-text"
                          value={pcSound.mode}
                          disabled={pcSound.active}
                          onChange={(e) =>
                            pcSound.setMode(e.target.value === "virtual" ? "virtual" : "all_pc")
                          }
                        >
                          <option value="virtual">Output device</option>
                          <option value="all_pc">All PC sound</option>
                        </select>
                      </label>
                      {pcSound.mode === "virtual" ? (
                        <p className={NOTE}>
                          Pick {phoneLabel} in Windows Sound or Volume Mixer to send specific apps
                          to this phone.
                        </p>
                      ) : (
                        <p className={NOTE}>Every sound on this PC plays on the phone.</p>
                      )}
                    </>
                  )}
                  <label className="flex items-center gap-2 text-[11px] text-text-muted cursor-pointer">
                    <input
                      type="checkbox"
                      checked={pcSound.alsoPlayOnPc}
                      onChange={(e) => pcSound.setAlsoPlayOnPc(e.target.checked)}
                    />
                    Also play on this PC
                  </label>
                  {!(sarReady && pcSound.mode === "virtual") && (
                    <p className={NOTE}>PC speakers play slightly ahead of the phone over Wi-Fi.</p>
                  )}
                  {sarReady && pcSound.mode === "virtual" && pcSound.alsoPlayOnPc && (
                    <p className={NOTE}>
                      This PC plays the same sound about 110 ms later to stay in sync with the
                      phone.
                    </p>
                  )}
                  {!sarReady && (
                    <p className={NOTE}>
                      {sar.installed
                        ? "The Windows output device could not be reached."
                        : "Installing the optional Synchronous Audio Router driver enables a dedicated Windows output device."}
                    </p>
                  )}
                  {pcSound.state === "asking" && (
                    <p className={NOTE}>Waiting for Allow on the phone.</p>
                  )}
                  {pcSound.state === "lost" && (
                    <p className={NOTE}>Connection lost. Reconnecting...</p>
                  )}
                  {pcSound.state === "live" &&
                    !pcSound.alsoPlayOnPc &&
                    pcSound.pcSpeakers === "unsupported" && (
                      <p className="text-[11px] font-medium text-status-warning">
                        Could not mute this PC&apos;s speakers; sound still plays on the phone.
                      </p>
                    )}
                  {pcSound.state === "ended" && pcSound.why && (
                    <p
                      className={
                        pcSound.why === "Stopped on the phone."
                          ? NOTE
                          : "text-[11px] font-medium text-status-warning"
                      }
                    >
                      {pcSound.why}
                    </p>
                  )}
                </>
              )}
              {state === "update" ? (
                <p className="text-[11px] font-medium text-status-warning">
                  Update the Companion on the phone.
                </p>
              ) : (
                <div className="flex flex-wrap gap-1.5">{actions(offer, index === 0 ? PRIMARY : BUTTON)}</div>
              )}
            </article>
          );
        })}
      </div>
    </section>
  );
}
