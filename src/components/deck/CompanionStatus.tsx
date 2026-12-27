import { useState } from "react";
import { TriangleAlert } from "lucide-react";
import { phoneLinkAnswer, phoneLinkUnpair, screenOpen } from "@/lib/tauri";
import { useCompanionLatency } from "@/lib/companionLatency";
import { MSG_DEBUGGING_OFF } from "@/lib/deviceStatus";
import { syncDevicesAndMigrate } from "@/lib/deviceSync";
import type { CompanionInfo, DeviceInfo } from "@/lib/types";

export type LatencyBand = "Good" | "Fair" | "Poor";

export function latencyBand(ms: number): LatencyBand {
  return ms < 50 ? "Good" : ms <= 150 ? "Fair" : "Poor";
}

type Tone = "plain" | "ok" | "warn" | "bad";

const TONES: Record<Tone, string> = {
  plain: "border-ink-700 bg-ink-800 text-text",
  ok: "border-transparent bg-status-success-bg text-status-success",
  warn: "border-transparent bg-status-warning-bg text-status-warning",
  bad: "border-transparent bg-status-danger-bg text-status-danger",
};

function Chip({ tone = "plain", children }: { tone?: Tone; children: string }) {
  return (
    <span
      className={`inline-flex items-center rounded border px-1.5 py-0.5 font-mono text-[11px] leading-[14px] tabular-nums whitespace-nowrap ${TONES[tone]}`}
    >
      {children}
    </span>
  );
}

function LatencyChip({ companion }: { companion: CompanionInfo }) {
  const sample = useCompanionLatency((s) => s.byDevice[companion.deviceId]);
  const rttMs = sample ?? companion.rttMs;
  if (!companion.connected || rttMs === null) return null;
  const band = latencyBand(rttMs);
  const tone: Tone = band === "Good" ? "ok" : band === "Fair" ? "warn" : "bad";
  return <Chip tone={tone}>{`${rttMs} ms · ${band}`}</Chip>;
}

/** How adb on this PC reaches the phone right now, if it does. */
function adbLink(device: DeviceInfo): "USB" | "Wireless" | null {
  if (device.state !== "device") return null;
  return device.transports?.usb ? "USB" : "Wireless";
}

/** The chips of a Companion phone's row in the device rail. */
export function CompanionChips({ device }: { device: DeviceInfo }) {
  const companion = device.companion;
  if (!companion) return null;
  const adb = adbLink(device);
  return (
    <>
      <Chip tone={companion.connected ? "ok" : "plain"}>
        {companion.connected ? "Companion" : "Companion offline"}
      </Chip>
      <LatencyChip companion={companion} />
      {adb && <Chip>{`adb · ${adb}`}</Chip>}
      {companion.connected && companion.foreignAdb && <Chip tone="bad">Unknown debugger</Chip>}
    </>
  );
}

const CARD = "rounded-xl border border-ink-700 bg-ink-900 px-4 py-3";
const BUTTON =
  "btn-tactile rounded-lg border border-ink-700 bg-ink-800 px-3 py-1.5 text-xs font-medium text-text-strong hover:border-text-muted cursor-pointer disabled:opacity-50";

/** The detail pane cards of a Companion phone. */
export function CompanionPanel({ device }: { device: DeviceInfo }) {
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const companion = device.companion;
  if (!companion) return null;

  const run = async (action: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await action();
      await syncDevicesAndMigrate(undefined, undefined, { force: true });
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
      setConfirming(false);
    }
  };

  const linked = Boolean(device.hw_serial);
  const adb = adbLink(device);
  const wifiOff =
    linked && companion.connected && companion.debug !== null && !companion.debug.wifi_enabled;
  const question = companion.linkQuestion;
  // SPEC-43: with adb there is today's Mirror; while the question is open there may be.
  const viewOnly = companion.connected && !adb && !question;

  const showScreen = () => {
    setError(null);
    screenOpen(companion.deviceId).catch((e) => setError(String(e)));
  };

  return (
    <div className="space-y-3">
      {companion.connected && companion.foreignAdb && (
        <div
          role="alert"
          className="rounded-xl border border-status-danger/40 bg-status-danger-bg px-4 py-3 text-xs text-status-danger"
        >
          <p className="flex items-center gap-2 font-semibold">
            <TriangleAlert className="h-4 w-4 shrink-0" />
            Another device is connected to this phone over debugging
          </p>
          <p className="mt-1">
            It is not one of your paired PCs. Check the phone and turn debugging off if you don't
            recognise it.
          </p>
        </div>
      )}

      <section className={CARD} aria-label="Companion link">
        <div className="flex flex-wrap items-center gap-2">
          <h3 className="flex-1 text-xs font-semibold text-text-strong">Companion link</h3>
          <Chip tone={companion.connected ? "ok" : "plain"}>
            {companion.connected ? "Connected" : "Offline"}
          </Chip>
          <LatencyChip companion={companion} />
          {!companion.connected && !confirming && (
            <button type="button" className={BUTTON} onClick={() => setConfirming(true)}>
              Remove
            </button>
          )}
        </div>
        <p className="mt-1 text-[11px] text-text-muted">Encrypted, on your local network.</p>
        {!companion.connected && confirming && (
          <div className="mt-2 flex flex-wrap items-center gap-2 text-xs text-text">
            <span className="flex-1">
              Remove the pairing with {companion.name}? Pair again to use it.
            </span>
            <button
              type="button"
              className={BUTTON}
              disabled={busy}
              onClick={() => void run(() => phoneLinkUnpair(companion.deviceId))}
            >
              Remove pairing
            </button>
            <button type="button" className={BUTTON} onClick={() => setConfirming(false)}>
              Keep
            </button>
          </div>
        )}
      </section>

      {question && (
        <section className={CARD} aria-label="Link this phone">
          <p className="text-xs text-text-strong">
            Is {companion.name} the same phone as {question.model}?
          </p>
          <div className="mt-2 flex gap-2">
            <button
              type="button"
              className={BUTTON}
              disabled={busy}
              onClick={() =>
                void run(() => phoneLinkAnswer(companion.deviceId, question.hwSerial, true))
              }
            >
              Same phone
            </button>
            <button
              type="button"
              className={BUTTON}
              disabled={busy}
              onClick={() =>
                void run(() => phoneLinkAnswer(companion.deviceId, question.hwSerial, false))
              }
            >
              No
            </button>
          </div>
        </section>
      )}

      {viewOnly && (
        <section className={CARD} aria-label="Screen">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="flex-1 text-xs font-semibold text-text-strong">Screen</h3>
            {companion.screen && (
              <>
                <Chip>View only</Chip>
                <button type="button" className={BUTTON} onClick={showScreen}>
                  Show screen
                </button>
              </>
            )}
          </div>
          <p className="mt-1 text-[11px] text-text-muted">
            {companion.screen
              ? "Opens the phone's screen in a window on this PC, after you allow it on the phone."
              : "Update the Companion on the phone to see its screen."}
          </p>
        </section>
      )}

      {linked && (adb || !wifiOff) && (
        <section className={CARD} aria-label="adb">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="flex-1 text-xs font-semibold text-text-strong">adb</h3>
            <Chip>{adb ? `${adb} debugging` : "Not connected from this PC"}</Chip>
          </div>
          <p className="mt-1 text-[11px] text-text-muted">
            {companion.camera
              ? "Used for Mirror, Flex and Audio."
              : "Used for Mirror, Flex, Audio and Camera."}
          </p>
        </section>
      )}

      {/* Not reached over adb, saved or not. While the link question is open it may well be. */}
      {!linked && !adb && !question && (
        <section className={CARD} aria-label="adb">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="flex-1 text-xs font-semibold text-text-strong">adb</h3>
            <Chip>Not connected</Chip>
          </div>
          <p className="mt-1 text-[11px] text-text-muted">
            {companion.screen
              ? "Mirror with control, and Flex,"
              : companion.camera
                ? "Mirror and Flex"
                : "Mirror, Flex and Camera"}{" "}
            need this PC to connect to the phone over Wireless Debugging. Connect the saved phone
            under Devices, or use Pair Device.
          </p>
        </section>
      )}

      {wifiOff && (
        <p
          role="status"
          className="flex items-center gap-2 rounded-lg border border-status-warning/40 bg-status-warning-bg px-3 py-2 text-xs text-status-warning"
        >
          <TriangleAlert className="h-3.5 w-3.5 shrink-0" />
          {MSG_DEBUGGING_OFF}
        </p>
      )}

      {error && (
        <p role="alert" className="text-xs text-status-danger">
          {error}
        </p>
      )}
    </div>
  );
}
