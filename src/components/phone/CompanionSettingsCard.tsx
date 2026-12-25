import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { phoneLinkSetForwarding, phoneLinkSettings, type CompanionSettings } from "@/lib/tauri";
import { getAppPolicy, type NotificationStorageSettings } from "@/lib/notificationStorage";
import { useAppStore } from "@/store/useAppStore";
import { AppAvatar } from "./AppAvatar";

const SEARCH_FROM = 9;
const MONEY_LINE = "Money does not record new transactions from this app while it is off.";
const REFRESH_EVENTS = ["phone-link-settings", "phone-link-status", "phone-link-changed"];

/** The same test the Money summary uses for an active app. */
function recordsMoney(storage: NotificationStorageSettings, pkg: string): boolean {
  const policy = getAppPolicy(storage, pkg);
  return policy.retention !== "none" && policy.moneySources.some((s) => s.enabled);
}

interface CompanionSettingsCardProps {
  serial: string;
}

/** What the phone sends to this PC, shown for any paired phone that has told us. */
export function CompanionSettingsCard({ serial }: CompanionSettingsCardProps) {
  const storage = useAppStore((s) => s.notificationStorage);
  const [settings, setSettings] = useState<CompanionSettings | null>(null);
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [busy, setBusy] = useState<ReadonlySet<string>>(new Set());
  const [error, setError] = useState<string | null>(null);

  // Only the newest reload for the phone now shown may write; an older or other answer is late.
  const newest = useRef(0);
  const currentSerial = useRef(serial);

  const reload = useCallback(async () => {
    const mine = ++newest.current;
    let next: CompanionSettings | null = null;
    try {
      next = (await phoneLinkSettings(serial)) ?? null;
    } catch {
      // No card without an answer.
    }
    if (mine === newest.current) setSettings(next);
  }, [serial]);

  useEffect(() => {
    currentSerial.current = serial;
    setSettings(null);
    setOpen(false);
    setQuery("");
    setError(null);
    setBusy(new Set());
    void reload();
    let gone = false;
    const unlisten: Array<() => void> = [];
    for (const name of REFRESH_EVENTS) {
      // Without the app runtime there is nothing to listen to.
      listen(name, () => void reload())
        .then((un) => (gone ? un() : unlisten.push(un)))
        .catch(() => {});
    }
    return () => {
      gone = true;
      unlisten.forEach((un) => un());
    };
  }, [reload, serial]);

  const change = useCallback(
    async (pkg: string, forwarded: boolean) => {
      setBusy((b) => new Set(b).add(pkg));
      setError(null);
      try {
        // The phone's new list updates the card; nothing is assumed here.
        await phoneLinkSetForwarding(serial, pkg, forwarded);
      } catch (e) {
        if (currentSerial.current === serial) setError(String(e));
      } finally {
        if (currentSerial.current === serial) {
          setBusy((b) => {
            const next = new Set(b);
            next.delete(pkg);
            return next;
          });
        }
      }
    },
    [serial],
  );

  if (!settings) return null;

  const editable = settings.canManage && settings.connected;
  const off = settings.apps.filter((a) => !a.forwarded).length;
  const summary = off > 0 ? `All apps except ${off}` : "All apps";
  const subtitle = !settings.connected
    ? "Phone is offline. Showing the last known settings."
    : settings.canManage
      ? "Changes apply on the phone, for all PCs."
      : "Managed on the phone";
  const needle = query.trim().toLowerCase();
  const shown = needle
    ? settings.apps.filter((a) => a.label.toLowerCase().includes(needle))
    : settings.apps;

  return (
    <section
      aria-labelledby="ov-companion-settings"
      className="rounded-xl border border-ink-700 bg-ink-900"
    >
      <div className="border-b border-ink-700 px-3.5 py-2.5">
        <h2 id="ov-companion-settings" className="text-xs font-semibold text-text-strong">
          Companion settings
        </h2>
        <p className="mt-0.5 text-xs text-text-muted">{subtitle}</p>
      </div>
      <div className="p-3.5">
        <div className="flex items-center justify-between gap-3">
          <div className="min-w-0">
            <div className="text-xs font-medium text-text-strong">Notifications sent to PCs</div>
            <div className="text-xs text-text-muted">{summary}</div>
          </div>
          <button
            type="button"
            aria-expanded={open}
            onClick={() => setOpen((v) => !v)}
            className="btn-tactile shrink-0 rounded-md border border-gold-400 px-2.5 py-1 text-[11px] font-medium text-gold-400 hover:bg-ink-800 cursor-pointer"
          >
            {open ? "Hide apps" : editable ? "Change" : "View apps"}
          </button>
        </div>

        {error && (
          <div
            role="alert"
            className="mt-3 rounded-lg border border-status-danger/40 bg-status-danger-bg px-3 py-2 text-xs text-status-danger"
          >
            {error}
          </div>
        )}

        {open && (
          <div className="mt-3 border-t border-ink-700 pt-3">
            {settings.apps.length >= SEARCH_FROM && (
              <input
                type="search"
                aria-label="Search apps"
                placeholder="Search apps"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                className="mb-2 w-full rounded-lg border border-ink-700 bg-ink-950 px-2.5 py-1.5 text-xs text-text-strong placeholder:text-text-muted"
              />
            )}
            {shown.length === 0 ? (
              <p className="py-3 text-xs text-text-muted">No app matches.</p>
            ) : (
              <ul className="divide-y divide-ink-800">
                {shown.map((a) => (
                  <li key={a.package} className="flex items-center gap-3 py-2">
                    <AppAvatar label={a.label} packageName={a.package} sizeClass="h-7 w-7 text-xs" />
                    <div className="min-w-0 flex-1">
                      <div className="truncate text-xs font-medium text-text-strong">{a.label}</div>
                      {!a.forwarded && recordsMoney(storage, a.package) && (
                        <div className="text-[11px] text-status-warning">{MONEY_LINE}</div>
                      )}
                    </div>
                    {editable ? (
                      <button
                        type="button"
                        role="switch"
                        aria-checked={a.forwarded}
                        aria-label={`Send ${a.label} to PCs`}
                        disabled={busy.has(a.package)}
                        onClick={() => void change(a.package, !a.forwarded)}
                        className={`btn-tactile relative inline-block h-[18px] w-8 shrink-0 rounded-full border-2 border-transparent transition-colors duration-150 ease-out cursor-pointer disabled:opacity-50 ${
                          a.forwarded ? "bg-gold-400" : "bg-ink-800 ring-1 ring-inset ring-ink-700"
                        }`}
                      >
                        <span
                          className={`block h-3.5 w-3.5 rounded-full transition-transform duration-150 ease-out ${
                            a.forwarded ? "translate-x-3.5 bg-ink-950" : "translate-x-0 bg-text-muted"
                          }`}
                        />
                      </button>
                    ) : (
                      <span className="shrink-0 text-xs text-text-muted">
                        {a.forwarded ? "Sent to PCs" : "Stays on phone"}
                      </span>
                    )}
                  </li>
                ))}
              </ul>
            )}
          </div>
        )}
      </div>
    </section>
  );
}
