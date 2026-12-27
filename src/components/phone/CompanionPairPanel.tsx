import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { QRCodeSVG } from "qrcode.react";
import { listen } from "@tauri-apps/api/event";
import { CheckCircle2, Loader2, RefreshCw } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useAppStore } from "@/store/useAppStore";
import { isCompanionSerial, phonePath } from "@/lib/deviceStatus";
import { CompanionInstallCard } from "./CompanionInstallCard";
import {
  phoneLinkCancelPairing,
  phoneLinkCurrentPin,
  phoneLinkListPhones,
  phoneLinkStartPairing,
  phoneLinkUnpair,
  type PhoneLinkPhone,
  type PhonePairingInfo,
} from "@/lib/tauri";

const CLOSE_AFTER_PAIRED_MS = 2_000;

type Status = { deviceId: string; name: string; connected: boolean };

/** "Pair a phone" for AnyLeap Companion (SPEC-35): QR or PIN, and the paired phones. */
export function CompanionPairPanel({ onClose }: { onClose: () => void }) {
  const [info, setInfo] = useState<PhonePairingInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const [phones, setPhones] = useState<PhoneLinkPhone[]>([]);
  const [pairedName, setPairedName] = useState<string | null>(null);
  const [confirming, setConfirming] = useState<string | null>(null);
  // Phones ready over adb: the card offers the install for those that need it. It does not
  // touch the pairing window: the code stays valid while an install runs.
  const devices = useAppStore((s) => s.devices);
  const adbPhones = useMemo(
    () => devices.filter((d) => phonePath(d) === "adb" && !isCompanionSerial(d.serial)),
    [devices],
  );

  // Phones that were already paired: only another one counts as "just paired".
  const known = useRef<Set<string> | null>(null);
  // True while this panel has a pairing window open on the desktop.
  const windowOpen = useRef(false);
  const close = useRef(onClose);
  close.current = onClose;

  const refreshPhones = useCallback(async () => {
    const list = await phoneLinkListPhones().catch(() => []);
    setPhones(list);
    return list;
  }, []);

  const start = useCallback(async () => {
    setError(null);
    setInfo(null);
    windowOpen.current = true;
    try {
      const next = await phoneLinkStartPairing();
      setNow(Date.now());
      setInfo(next);
    } catch (e) {
      windowOpen.current = false;
      setError(String(e));
    }
  }, []);

  const voidCode = useCallback(() => {
    if (!windowOpen.current) return;
    windowOpen.current = false;
    void phoneLinkCancelPairing().catch(() => {});
  }, []);

  useEffect(() => {
    let alive = true;
    let unlisten: (() => void) | undefined;
    // Deferred so a mount that is torn down at once (strict mode) opens no window.
    const timer = setTimeout(async () => {
      const stop = await listen<Status>("phone-link-status", (event) => {
        const { deviceId, name, connected } = event.payload;
        if (connected && known.current && !known.current.has(deviceId)) {
          // The desktop closes the window itself after one pairing.
          windowOpen.current = false;
          setPairedName(name);
        }
        void refreshPhones();
      });
      if (!alive) return stop();
      unlisten = stop;
      const list = await refreshPhones();
      if (!alive) return;
      known.current = new Set(list.map((p) => p.deviceId));
      await start();
      if (!alive) voidCode();
    }, 0);
    return () => {
      alive = false;
      clearTimeout(timer);
      unlisten?.();
      voidCode();
    };
  }, [refreshPhones, start, voidCode]);

  useEffect(() => {
    if (!pairedName) return;
    const timer = setTimeout(() => close.current(), CLOSE_AFTER_PAIRED_MS);
    return () => clearTimeout(timer);
  }, [pairedName]);

  const secondsLeft = info ? Math.max(0, Math.ceil((info.expiresAtMs - now) / 1000)) : 0;
  const live = info !== null && secondsLeft > 0 && !pairedName;

  useEffect(() => {
    if (!live) return;
    const timer = setInterval(async () => {
      setNow(Date.now());
      const pin = await phoneLinkCurrentPin().catch(() => null);
      if (pin) setInfo((current) => (current ? { ...current, pin } : current));
    }, 1_000);
    return () => clearInterval(timer);
  }, [live]);

  async function remove(deviceId: string) {
    setConfirming(null);
    try {
      await phoneLinkUnpair(deviceId);
    } catch (e) {
      setError(String(e));
    }
    await refreshPhones();
  }

  const mmss = `${Math.floor(secondsLeft / 60)}:${String(secondsLeft % 60).padStart(2, "0")}`;

  return (
    <div className="space-y-4">
      {!pairedName &&
        adbPhones.map((d) => (
          <CompanionInstallCard
            key={d.serial}
            serial={d.serial}
            deviceName={d.model ?? undefined}
            inPairing
          />
        ))}
      {pairedName ? (
        <p
          role="status"
          className="flex items-center justify-center gap-2 py-8 text-sm text-text-strong"
        >
          <CheckCircle2 className="h-5 w-5 text-status-success" aria-hidden />
          Paired with {pairedName}
        </p>
      ) : (
        <div className="space-y-3 text-center">
          <p className="text-xs text-text-muted">Scan with AnyLeap Companion</p>
          {live ? (
            <>
              <div className="flex justify-center">
                {/* Black on white regardless of theme: scanners need the contrast. */}
                <div className="rounded-md bg-white p-3">
                  <QRCodeSVG
                    value={info.qrUri}
                    size={208}
                    fgColor="#000000"
                    bgColor="#ffffff"
                    role="img"
                    aria-label="Pairing QR code"
                  />
                </div>
              </div>
              <p className="text-xs text-text-muted">or enter this PIN on the phone</p>
              <p className="font-mono text-3xl font-semibold tracking-widest text-text-strong tabular-nums">
                {info.pin.slice(0, 3)} {info.pin.slice(3)}
              </p>
              <p className="text-xs text-text">
                Check the phone shows{" "}
                {/* Its own line, breaking between groups only: never inside one. */}
                <b className="block font-mono text-gold-400">
                  {info.shortCode.split("-").map((group, i, all) => (
                    <span key={i} className="inline-block whitespace-nowrap">
                      {group}
                      {i < all.length - 1 && "-"}
                    </span>
                  ))}
                </b>
              </p>
              <p className="text-xs text-text-muted tabular-nums">
                Expires in {mmss} · One phone per code
              </p>
            </>
          ) : error ? (
            <p role="alert" className="py-4 text-sm text-status-danger">
              {error}
            </p>
          ) : info ? (
            <p role="status" className="py-4 text-sm text-text">
              Code expired
            </p>
          ) : (
            <p className="flex items-center justify-center gap-2 py-4 text-sm text-text-muted">
              <Loader2 className="h-4 w-4 animate-spin" aria-hidden />
              Preparing a code…
            </p>
          )}
          <div className="flex justify-center gap-2">
            {!live && (error || info) && (
              <Button size="sm" onClick={() => void start()}>
                <RefreshCw className="h-4 w-4" aria-hidden />
                {error ? "Try again" : "New code"}
              </Button>
            )}
            <Button
              size="sm"
              variant="outline"
              onClick={() => {
                voidCode();
                onClose();
              }}
            >
              Cancel
            </Button>
          </div>
        </div>
      )}

      {phones.length > 0 && (
        <section aria-label="Paired phones" className="space-y-1 border-t border-ink-700 pt-3">
          <h4 className="text-xs font-medium text-text-muted">Paired phones</h4>
          <ul className="space-y-1">
            {phones.map((phone) => (
              <li key={phone.deviceId} className="flex min-h-9 items-center gap-2 text-sm">
                <span className="min-w-0 flex-1 truncate text-text-strong">{phone.name}</span>
                {confirming === phone.deviceId ? (
                  <>
                    <span className="text-xs text-text-muted">Remove this phone?</span>
                    <Button size="sm" variant="destructive" onClick={() => void remove(phone.deviceId)}>
                      Remove
                    </Button>
                    <Button size="sm" variant="ghost" onClick={() => setConfirming(null)}>
                      Keep
                    </Button>
                  </>
                ) : (
                  <>
                    <span
                      className={
                        phone.connected ? "text-xs text-status-success" : "text-xs text-text-muted"
                      }
                    >
                      {phone.connected ? "Connected" : "Not connected"}
                    </span>
                    <Button
                      size="sm"
                      variant="ghost"
                      aria-label={`Remove ${phone.name}`}
                      onClick={() => setConfirming(phone.deviceId)}
                    >
                      Remove
                    </Button>
                  </>
                )}
              </li>
            ))}
          </ul>
        </section>
      )}
    </div>
  );
}
