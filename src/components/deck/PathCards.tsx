/** The two paths to a phone: the Companion link and debugging. */
import { useState, type ReactNode } from "react";
import {
  Link2,
  Phone,
  RefreshCw,
  Send,
  Stethoscope,
  Trash2,
  Unplug,
} from "lucide-react";
import type { PhoneOffers } from "@/lib/deviceOffers";
import { MSG_DEBUGGING_OFF } from "@/lib/deviceStatus";
import { syncDevicesAndMigrate } from "@/lib/deviceSync";
import { openUrlOnDevice, phoneLinkUnpair, placeCall } from "@/lib/tauri";
import type { CompanionInfo } from "@/lib/types";
import { useAppStore } from "@/store/useAppStore";
import { logActivity } from "@/stores/activityStore";
import { Chip, CompanionStateChip } from "./Chip";
import { BUTTON, CARD, HEADING, NOTE, PRIMARY } from "./ui";

function companionText(companion: CompanionInfo | null): string {
  if (!companion) {
    return "Optional. Messages, notifications, Money and gallery come through AnyLeap Companion.";
  }
  return companion.connected
    ? "Messages, notifications, Money, gallery, files, camera and screen. Encrypted, on your local network."
    : "Open AnyLeap Companion on the phone, on the same Wi-Fi.";
}

export function CompanionCard({ companion }: { companion: CompanionInfo | null }) {
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const remove = async () => {
    setBusy(true);
    setError(null);
    try {
      await phoneLinkUnpair(companion!.deviceId);
      await syncDevicesAndMigrate(undefined, undefined, { force: true });
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
      setConfirming(false);
    }
  };

  return (
    <section className={`${CARD} space-y-1.5`} aria-label="Companion">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 className={HEADING}>Companion</h3>
        <CompanionStateChip companion={companion} />
      </div>
      <p className={NOTE}>{companionText(companion)}</p>
      {companion && !companion.connected && !confirming && (
        <button type="button" className={BUTTON} onClick={() => setConfirming(true)}>
          Remove
        </button>
      )}
      {companion && !companion.connected && confirming && (
        <div className="flex flex-wrap items-center gap-2 text-xs text-text">
          <span className="w-full">Remove the pairing with {companion.name}? Pair again to use it.</span>
          <button type="button" className={BUTTON} disabled={busy} onClick={() => void remove()}>
            Remove pairing
          </button>
          <button type="button" className={BUTTON} onClick={() => setConfirming(false)}>
            Keep
          </button>
        </div>
      )}
      {error && (
        <p role="alert" className="text-xs text-status-danger">
          {error}
        </p>
      )}
    </section>
  );
}

interface DebuggingCardProps {
  offers: PhoneOffers;
  companion: CompanionInfo | null;
  /** The adb serial, while adb is connected. */
  adbSerial: string | null;
  unauthorized: boolean;
  reconnecting: boolean;
  /** What More shows: where the phone is, or was, reached. */
  addresses: string[];
  onReconnect?: () => Promise<void>;
  onDisconnect?: () => Promise<void>;
  onForget?: () => Promise<void>;
  onTroubleshoot: () => void;
  onRescan: () => Promise<void>;
  deviceId?: string;
}

function debuggingText({ offers, unauthorized, reconnecting }: DebuggingCardProps): string {
  if (offers.adb) return "Adds control from this PC, Flex and phone audio.";
  if (unauthorized) return "Allow USB debugging on the phone, in the question it shows.";
  if (reconnecting) return "Reconnecting…";
  if (offers.debugging === "Off" && !offers.neverPaired) return MSG_DEBUGGING_OFF;
  return "Optional. Only for controlling the phone from this PC, Flex and phone audio.";
}

export function DebuggingCard(props: DebuggingCardProps) {
  const { offers, adbSerial, addresses } = props;
  const setError = useAppStore((s) => s.setError);
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [quick, setQuick] = useState<"url" | "call" | null>(null);
  const [input, setInput] = useState("");
  const [note, setNote] = useState<string | null>(null);

  const run = async (action: () => Promise<unknown>) => {
    setBusy(true);
    try {
      await action();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const openQuick = async (kind: "url" | "call") => {
    if (quick === kind) return setQuick(null);
    setNote(null);
    setInput("");
    setQuick(kind);
    if (kind !== "url") return;
    try {
      const clip = (await navigator.clipboard.readText()).trim();
      if (/^(https?:\/\/|geo:|mailto:)/i.test(clip)) setInput(clip);
    } catch {
      // clipboard may be unavailable
    }
  };

  const submit = () => {
    if (!adbSerial || !input.trim()) return;
    setError(null);
    void run(async () => {
      if (quick === "url") {
        await openUrlOnDevice(adbSerial, input);
        logActivity({
          kind: "device",
          title: "Opened link on phone",
          detail: input.trim(),
          deviceId: props.deviceId,
        });
      } else {
        const said = await placeCall(adbSerial, input);
        logActivity({
          kind: "device",
          title: "Call placed",
          detail: said ? `${input.trim()} (${said})` : input.trim(),
          deviceId: props.deviceId,
        });
        if (said) setNote(said);
      }
      setQuick(null);
    });
  };

  const action = (label: string, icon: ReactNode, onClick: () => void, pressed?: boolean) => (
    <button type="button" className={BUTTON} disabled={busy} aria-expanded={pressed} onClick={onClick}>
      {icon}
      {label}
    </button>
  );
  const iconClass = "h-3.5 w-3.5";

  return (
    <section className={`${CARD} space-y-1.5`} aria-label="Debugging">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 className={HEADING}>Debugging</h3>
        <Chip tone={offers.adb ? "ok" : "plain"}>{offers.debugging}</Chip>
      </div>
      <p className={NOTE}>{debuggingText(props)}</p>
      <button type="button" className={BUTTON} aria-expanded={open} onClick={() => setOpen(!open)}>
        More
      </button>
      {open && (
        <div className="space-y-2 border-t border-ink-700 pt-2">
          {addresses.map((address) => (
            <p key={address} className="break-all font-mono text-[11px] text-text-muted select-text">
              {address}
            </p>
          ))}
          <div className="flex flex-wrap gap-1.5">
            {props.onReconnect &&
              action("Reconnect", <RefreshCw className={iconClass} aria-hidden="true" />, () =>
                void run(props.onReconnect!),
              )}
            {props.onDisconnect &&
              action("Disconnect", <Unplug className={iconClass} aria-hidden="true" />, () =>
                void run(props.onDisconnect!),
              )}
            {adbSerial &&
              action("Open link", <Link2 className={iconClass} aria-hidden="true" />, () =>
                void openQuick("url"), quick === "url",
              )}
            {adbSerial &&
              action("Call", <Phone className={iconClass} aria-hidden="true" />, () =>
                void openQuick("call"), quick === "call",
              )}
            {action("Troubleshoot", <Stethoscope className={iconClass} aria-hidden="true" />, props.onTroubleshoot)}
            {action("Rescan devices", <RefreshCw className={iconClass} aria-hidden="true" />, () =>
              void run(props.onRescan),
            )}
            {props.onForget &&
              action("Forget", <Trash2 className={iconClass} aria-hidden="true" />, () =>
                void run(props.onForget!),
              )}
          </div>
          {quick && adbSerial && (
            <div className="flex items-center gap-1.5">
              <input
                type={quick === "call" ? "tel" : "url"}
                aria-label={quick === "url" ? "Link to open on the phone" : "Number to call"}
                value={input}
                autoFocus
                onChange={(e) => setInput(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") submit();
                  if (e.key === "Escape") setQuick(null);
                }}
                placeholder={quick === "url" ? "https://…" : "+1 555 123 4567"}
                className="h-8 min-w-0 flex-1 rounded-lg border border-ink-700 bg-ink-800 px-2 text-xs text-text-strong placeholder:text-text-muted focus:border-gold-400"
              />
              <button
                type="button"
                className={PRIMARY}
                disabled={busy || !input.trim()}
                aria-label={quick === "url" ? "Open on phone" : "Place call"}
                onClick={submit}
              >
                <Send className={iconClass} aria-hidden="true" />
              </button>
            </div>
          )}
          {note && <p className="text-[11px] text-status-warning">{note}</p>}
        </div>
      )}
    </section>
  );
}
