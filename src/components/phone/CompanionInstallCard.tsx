import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  phoneLinkInstallCompanion,
  phoneLinkInstallState,
  type InstallError,
  type InstallState,
} from "@/lib/tauri";
import { isLinkOnly, isWifiSerial, MSG_UNREACHABLE } from "@/lib/deviceStatus";
import { useAppStore } from "@/store/useAppStore";

/** The phone's connection changed: what it has is read again. Never on a timer. */
/** `phone-link-install` comes from the backend when an install ends, whichever view started it. */
const REFRESH_EVENTS = ["phone-link-status", "phone-link-changed", "phone-link-install"];

const ERRORS: Record<InstallError, { title: string; body: string; retry: boolean }> = {
  signature: {
    title: "This PC cannot update the installed app",
    body: "It was signed with a different key. Removing it would also delete the money history on the phone, so nothing was changed.",
    // Trying again would do the same; removing the app is not offered.
    retry: false,
  },
  storage: {
    title: "The phone is out of space",
    body: "Free some space on the phone, then try again. The version on the phone was not changed.",
    retry: true,
  },
  refused: {
    title: "The phone did not allow it",
    body: "Allow the install on the phone, or allow USB debugging for this PC, then try again. The version on the phone was not changed.",
    retry: true,
  },
  timeout: {
    title: "The phone did not answer",
    // The phone may have finished: nothing is claimed about the version.
    body: "Check the phone, then look again.",
    retry: true,
  },
  disconnected: {
    title: "The phone disconnected",
    body: "Connect it again to see what is installed.",
    retry: true,
  },
  busy: {
    title: "An install is already running",
    body: "Wait for it to finish.",
    retry: false,
  },
  failed: {
    title: "The install failed",
    body: "Try again, or restart the phone.",
    retry: true,
  },
};

function errorClass(e: unknown): InstallError {
  const text = String(e).trim().replace(/^Error:\s*/, "");
  return text in ERRORS ? (text as InstallError) : "failed";
}

interface CompanionInstallCardProps {
  serial: string;
  /** The phone's name, when the card is one of several. */
  deviceName?: string;
  /** After a first install: opens the pairing. Without it the text only says to pair. */
  onPair?: () => void;
  /** In the pairing panel the card shows only what can be installed or updated. */
  inPairing?: boolean;
  /** The "Needs the Companion" row of the Devices page (SPEC-44). */
  row?: boolean;
}

/**
 * Install or update AnyLeap Companion on a phone connected over adb (SPEC-35 Phase 5a). A phone
 * without adb only learns here that its Companion is outdated.
 */
export function CompanionInstallCard({
  serial,
  deviceName,
  onPair,
  inPairing = false,
  row = false,
}: CompanionInstallCardProps) {
  const [state, setState] = useState<InstallState | null>(null);
  const [running, setRunning] = useState(false);
  const [installed, setInstalled] = useState(false);
  const [error, setError] = useState<InstallError | null>(null);

  // Only the newest answer for the phone shown now may write; a late one is dropped.
  const newest = useRef(0);
  const currentSerial = useRef(serial);
  const busy = useRef(false);
  const wasMissing = useRef(false);
  // The error of this card's own install: only a change of the connection or a new click ends it,
  // not the `phone-link-install` event of that same install.
  const ownError = useRef(false);

  const reload = useCallback(async () => {
    if (busy.current) return;
    const mine = ++newest.current;
    let next: InstallState | null = null;
    try {
      next = await phoneLinkInstallState(serial);
    } catch {
      // A phone that does not answer (offline, not allowed yet) has no card.
    }
    if (mine !== newest.current || busy.current) return;
    setState(next);
    // A read that worked ends an error, except a signature clash that is still there.
    if (next && !ownError.current) {
      setError((e) => (e === "signature" && next.state === "outdated" ? e : null));
    }
  }, [serial]);

  useEffect(() => {
    currentSerial.current = serial;
    newest.current++;
    busy.current = false;
    setState(null);
    setRunning(false);
    setInstalled(false);
    setError(null);
    ownError.current = false;
    void reload();
    let gone = false;
    const unlisten: Array<() => void> = [];
    for (const name of REFRESH_EVENTS) {
      listen(name, () => {
        if (name !== "phone-link-install") ownError.current = false;
        void reload();
      })
        .then((un) => (gone ? un() : unlisten.push(un)))
        .catch(() => {});
    }
    return () => {
      gone = true;
      unlisten.forEach((un) => un());
    };
  }, [reload, serial]);

  const install = useCallback(async () => {
    // A second click during an install starts nothing.
    if (busy.current) return;
    busy.current = true;
    newest.current++;
    wasMissing.current = state?.state === "missing";
    const mine = serial;
    setRunning(true);
    setError(null);
    ownError.current = false;
    try {
      const next = await phoneLinkInstallCompanion(serial);
      if (currentSerial.current !== mine) return;
      setState(next);
      if (next.state === "current") setInstalled(wasMissing.current);
    } catch (e) {
      if (currentSerial.current !== mine) return;
      ownError.current = true;
      setError(errorClass(e));
    } finally {
      if (currentSerial.current === mine) {
        busy.current = false;
        setRunning(false);
      }
    }
  }, [serial, state]);

  // Without adb there is nothing to press: only the version is worth saying.
  const noAdb = useAppStore((s) => isLinkOnly(serial, s.devices));
  const refused = useAppStore((s) =>
    s.devices.some((d) => d.serial === serial && d.state === "unauthorized"),
  );
  const upToDate = state?.state === "current" || state?.state === "newer";
  if (noAdb && state?.state !== "outdated" && !upToDate) return null;

  const name = deviceName || "this phone";
  const heading = (text: string, tone = "text-text-strong") => (
    <h2 className={`text-xs font-semibold ${tone}`}>{text}</h2>
  );
  const button = (label: string, onClick: () => void, primary = true, disabled = false) => (
    <button
      type="button"
      disabled={disabled}
      onClick={onClick}
      className={`btn-tactile mt-2.5 rounded-md border px-3 py-1 text-xs font-semibold cursor-pointer disabled:cursor-default disabled:opacity-55 ${
        primary
          ? "border-gold-400 bg-gold-400 text-ink-950"
          : "border-ink-700 bg-ink-800 text-text-strong"
      }`}
    >
      {label}
    </button>
  );

  let content: React.ReactNode = null;
  if (running || state?.state === "installing") {
    content = (
      <>
        {heading("Installing AnyLeap Companion…")}
        <p role="status" className="mt-0.5 text-xs text-status-warning">
          Check the phone if it asks for permission.
        </p>
        {button("Installing…", () => {}, false, true)}
      </>
    );
  } else if (installed) {
    content = (
      <>
        {heading("Installed", "text-status-success")}
        <p className="mt-0.5 text-xs text-text-muted">
          Allow notifications on the phone, then pair it.
        </p>
        {onPair && button("Pair this phone", onPair)}
      </>
    );
  } else if (error) {
    const e = ERRORS[error];
    content = (
      <>
        {heading(e.title, "text-status-danger")}
        <p role="alert" className="mt-0.5 text-xs text-text-muted">
          {error === "disconnected" && isWifiSerial(serial) ? MSG_UNREACHABLE : e.body}
        </p>
        {e.retry && button("Try again", () => void install(), false)}
      </>
    );
  } else if (state?.state === "missing") {
    content = (
      <>
        {heading(`AnyLeap Companion is not on ${name}`)}
        <p className="mt-0.5 text-xs text-text-muted">
          Notifications, messages, money, gallery and sharing without debugging.
        </p>
        {button(row ? "Install Companion" : "Install on phone", () => void install())}
      </>
    );
  } else if (state?.state === "outdated") {
    content = (
      <>
        {heading("Update AnyLeap Companion")}
        <p className="mt-0.5 text-xs text-text-muted">
          The phone has {state.installed}, this PC brings {state.bundled}.{" "}
          {!noAdb
            ? "Your data on the phone stays."
            : refused
              ? "Allow USB debugging on the phone, or turn on Wireless debugging, to update from here."
              : "Turn on Wireless debugging on the phone to update from here."}
        </p>
        {!noAdb && button("Update", () => void install())}
      </>
    );
  } else if (upToDate && row) {
    content = (
      <>
        {heading("Open the Companion on the phone")}
        <p className="mt-0.5 text-xs text-text-muted">
          It is installed. Open it on the same Wi-Fi as this PC.
        </p>
        {onPair && button("Pair this phone", onPair)}
      </>
    );
  } else if (upToDate && !inPairing) {
    content = (
      <>
        {heading("Companion is up to date")}
        <p className="mt-0.5 text-xs text-text-muted">Version {state.installed}</p>
      </>
    );
  } else if (state?.state === "unsupported" && !inPairing) {
    content = (
      <>
        {heading("This phone cannot run the Companion")}
        <p className="mt-0.5 text-xs text-text-muted">
          It needs Android 10 or newer and a 64-bit ARM processor.
        </p>
      </>
    );
  }
  if (!content) return null;

  return (
    <section
      aria-label="AnyLeap Companion install"
      // The row of the Devices page is a card already.
      className={row ? "border-t border-ink-700 pt-2.5" : "rounded-xl border border-ink-700 bg-ink-900 px-3.5 py-3"}
    >
      {content}
    </section>
  );
}
