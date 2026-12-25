import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  phoneLinkCopyMoneySources,
  phoneLinkMoneySources,
  phoneLinkSetMoneySources,
  type MoneySourcesCopyReport,
  type PhoneMoneySource,
  type PhoneMoneySources,
} from "@/lib/tauri";
import {
  MONEY_SOURCE_TYPE_LABELS,
  RULE_TEMPLATES_BY_TYPE,
  createMoneySourceId,
  type MoneySourceType,
} from "@/lib/notificationStorage";
import { useAppStore } from "@/store/useAppStore";
import { AppAvatar } from "./AppAvatar";

const REFRESH_EVENTS = [
  "phone-link-money",
  "phone-link-settings",
  "phone-link-status",
  "phone-link-changed",
];
const TYPES = Object.keys(MONEY_SOURCE_TYPE_LABELS) as MoneySourceType[];

const apps = (n: number) => (n === 1 ? "1 app" : `${n} apps`);

const sourceName = (s: PhoneMoneySource) => s.label || MONEY_SOURCE_TYPE_LABELS[s.type];

/** An app's sources as the phone announced them, for comparing. */
const listOf = (v: PhoneMoneySources | null, pkg: string) =>
  JSON.stringify(v?.apps.find((a) => a.package === pkg)?.sources ?? []);

interface Draft {
  pkg: string;
  type: MoneySourceType;
  name: string;
}

interface CompanionMoneySourcesCardProps {
  serial: string;
}

/** The Money sources the phone reads, changed from this PC when the phone allows it. */
export function CompanionMoneySourcesCard({ serial }: CompanionMoneySourcesCardProps) {
  const storage = useAppStore((s) => s.notificationStorage);
  const [view, setView] = useState<PhoneMoneySources | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [draft, setDraft] = useState<Draft | null>(null);
  const [removing, setRemoving] = useState<{ pkg: string; id: string } | null>(null);
  const [report, setReport] = useState<MoneySourcesCopyReport | null>(null);
  // What was last sent for an app, until the phone announces a different list for it: the
  // phone saves and announces its new settings later, and a second change in between must
  // build on this one. Only used to build the next request, never shown.
  const [sent, setSent] = useState<Record<string, { base: string; sources: PhoneMoneySource[] }>>(
    {},
  );

  // Only the newest reload for the phone now shown may write.
  const newest = useRef(0);
  const shownView = useRef<PhoneMoneySources | null>(null);
  const currentSerial = useRef(serial);
  // The request that holds `busy`: a newer phone or request takes it over, so an old one that
  // ends later cannot clear it.
  const holder = useRef(0);

  const reload = useCallback(async () => {
    const mine = ++newest.current;
    let next: PhoneMoneySources | null = null;
    try {
      next = (await phoneLinkMoneySources(serial)) ?? null;
    } catch {
      // No card without an answer.
    }
    if (mine !== newest.current) return;
    setView(next);
    setSent((old) =>
      Object.fromEntries(
        Object.entries(old).filter(
          ([pkg, o]) => listOf(next, pkg) === o.base,
        ),
      ),
    );
  }, [serial]);

  useEffect(() => {
    currentSerial.current = serial;
    holder.current++;
    setBusy(false);
    setView(null);
    setSent({});
    setError(null);
    setDraft(null);
    setRemoving(null);
    setReport(null);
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

  const send = useCallback(
    async (pkg: string, sources: PhoneMoneySource[]): Promise<boolean> => {
      const mine = ++holder.current;
      setBusy(true);
      setError(null);
      try {
        // The phone's next settings update the card; nothing is assumed here.
        await phoneLinkSetMoneySources(serial, pkg, sources);
        if (currentSerial.current === serial) {
          setSent((old) => ({ ...old, [pkg]: { base: listOf(shownView.current, pkg), sources } }));
        }
        return true;
      } catch (e) {
        if (currentSerial.current === serial) setError(String(e));
        return false;
      } finally {
        if (holder.current === mine) setBusy(false);
      }
    },
    [serial],
  );

  const copy = useCallback(async () => {
    const mine = ++holder.current;
    setBusy(true);
    setError(null);
    setReport(null);
    try {
      const done = await phoneLinkCopyMoneySources(serial);
      if (currentSerial.current === serial) setReport(done);
    } catch (e) {
      if (currentSerial.current === serial) setError(String(e));
    } finally {
      if (holder.current === mine) setBusy(false);
    }
  }, [serial]);

  if (!view) return null;
  shownView.current = view;
  // The sources of an app to build a request on: what was sent last, else what the phone said.
  const sourcesOf = (pkg: string) =>
    sent[pkg]?.sources ?? view.apps.find((a) => a.package === pkg)?.sources ?? [];

  const editable = view.canManage && view.connected;
  const subtitle = !view.connected
    ? "Phone is offline. Showing the last known sources."
    : view.canManage
      ? "Changes apply on the phone, for all PCs."
      : "Managed on the phone";

  const phoneReads = new Set(view.apps.map((a) => a.package));
  const pcApps = Object.entries(storage.perApp)
    .filter(([, p]) => p.moneySources.length > 0)
    .map(([pkg]) => pkg);
  const pcOnly = pcApps.filter((pkg) => !phoneReads.has(pkg));
  const phoneEmpty = view.apps.length === 0;
  const canCopy = editable && phoneEmpty && pcApps.length > 0;
  const mixed = !phoneEmpty && pcOnly.length > 0;

  const toggle = (pkg: string, id: string) =>
    send(
      pkg,
      sourcesOf(pkg).map((s) => (s.id === id ? { ...s, enabled: !s.enabled } : s)),
    );

  const confirmRemove = async () => {
    if (!removing) return;
    const left = sourcesOf(removing.pkg).filter((s) => s.id !== removing.id);
    if (await send(removing.pkg, left)) setRemoving(null);
  };

  const saveDraft = async () => {
    if (!draft || !draft.pkg) return;
    const existing = sourcesOf(draft.pkg);
    const added: PhoneMoneySource = {
      id: createMoneySourceId(
        existing.map((s) => ({ ...s, label: s.label ?? undefined })),
        draft.type,
      ),
      type: draft.type,
      ruleTemplate: RULE_TEMPLATES_BY_TYPE[draft.type][0].id,
      enabled: true,
      label: draft.name.trim() || undefined,
    };
    if (await send(draft.pkg, [...existing, added])) setDraft(null);
  };

  const reportLines = report && [
    `Copied the sources of ${apps(report.copied)}.`,
    ...(report.missing.length > 0
      ? [`Not on the phone: ${report.missing.join(", ")}.`]
      : []),
    ...(report.stopped
      ? [`Stopped: ${report.stopped}. Add the rest to carry on.`]
      : []),
  ];

  const button =
    "btn-tactile shrink-0 rounded-md border border-gold-400 px-2.5 py-1 text-[11px] font-medium text-gold-400 hover:bg-ink-800 cursor-pointer disabled:opacity-50";
  const field =
    "rounded-lg border border-ink-700 bg-ink-950 px-2.5 py-1.5 text-xs text-text-strong";

  return (
    <section
      aria-labelledby="ov-money-sources"
      className="rounded-xl border border-ink-700 bg-ink-900"
    >
      <div className="border-b border-ink-700 px-3.5 py-2.5">
        <h2 id="ov-money-sources" className="text-xs font-semibold text-text-strong">
          Money sources
        </h2>
        <p className="mt-0.5 text-xs text-text-muted">{subtitle}</p>
      </div>
      <div className="space-y-3 p-3.5">
        {view.apps.length === 0 ? (
          <p className="text-xs text-text-muted">The phone has no Money sources yet.</p>
        ) : (
          <ul className="divide-y divide-ink-800">
            {view.apps.map((app) => (
              <li key={app.package} className="py-2">
                <div className="flex items-center gap-3">
                  <AppAvatar label={app.label} packageName={app.package} sizeClass="h-7 w-7 text-xs" />
                  <div className="min-w-0 flex-1 truncate text-xs font-medium text-text-strong">
                    {app.label}
                  </div>
                </div>
                <ul className="mt-1.5 space-y-1 pl-10">
                  {app.sources.map((s) => (
                    <li key={s.id} className="flex flex-wrap items-center gap-2 text-xs">
                      <span className="min-w-0 flex-1 truncate text-text">
                        {sourceName(s)}
                        <span className="ml-1.5 text-[11px] text-text-muted">
                          {MONEY_SOURCE_TYPE_LABELS[s.type]}
                        </span>
                      </span>
                      {editable ? (
                        <>
                          <button
                            type="button"
                            role="switch"
                            aria-checked={s.enabled}
                            aria-label={`Read ${sourceName(s)} in ${app.label}`}
                            disabled={busy}
                            onClick={() => void toggle(app.package, s.id)}
                            className={`btn-tactile relative inline-block h-[18px] w-8 shrink-0 rounded-full border-2 border-transparent transition-colors duration-150 ease-out cursor-pointer disabled:opacity-50 ${
                              s.enabled ? "bg-gold-400" : "bg-ink-800 ring-1 ring-inset ring-ink-700"
                            }`}
                          >
                            <span
                              className={`block h-3.5 w-3.5 rounded-full transition-transform duration-150 ease-out ${
                                s.enabled ? "translate-x-3.5 bg-ink-950" : "translate-x-0 bg-text-muted"
                              }`}
                            />
                          </button>
                          <button
                            type="button"
                            aria-label={`Remove ${sourceName(s)} from ${app.label}`}
                            disabled={busy}
                            onClick={() => setRemoving({ pkg: app.package, id: s.id })}
                            className="cursor-pointer rounded border border-ink-700 bg-ink-800 px-2 py-0.5 text-[11px] text-text hover:border-status-danger/60 hover:text-status-danger disabled:opacity-50"
                          >
                            Remove
                          </button>
                        </>
                      ) : (
                        <span className="shrink-0 text-text-muted">
                          {s.enabled ? "On" : "Off"}
                        </span>
                      )}
                      {removing?.pkg === app.package && removing.id === s.id && (
                        <div className="basis-full rounded-lg border border-ink-700 bg-ink-950 p-2.5">
                          <p className="text-xs text-text">
                            Saved transactions stay. Only new ones from this source stop.
                          </p>
                          <div className="mt-2 flex gap-2">
                            <button
                              type="button"
                              disabled={busy}
                              onClick={() => void confirmRemove()}
                              className={button}
                            >
                              Remove source
                            </button>
                            <button
                              type="button"
                              onClick={() => setRemoving(null)}
                              className="cursor-pointer text-[11px] text-text-muted hover:text-text-strong"
                            >
                              Cancel
                            </button>
                          </div>
                        </div>
                      )}
                    </li>
                  ))}
                </ul>
              </li>
            ))}
          </ul>
        )}

        {editable && !draft && (
          <button
            type="button"
            onClick={() =>
              setDraft({
                pkg: view.phoneApps[0]?.package ?? "",
                type: "bank",
                name: "",
              })
            }
            className={button}
          >
            Add a source
          </button>
        )}
        {editable && draft && (
          <div className="space-y-2 rounded-lg border border-ink-700 bg-ink-950 p-2.5">
            <div className="flex flex-wrap gap-2">
              <select
                aria-label="App"
                value={draft.pkg}
                onChange={(e) => setDraft({ ...draft, pkg: e.target.value })}
                className={field}
              >
                {view.phoneApps.map((a) => (
                  <option key={a.package} value={a.package}>
                    {a.label}
                  </option>
                ))}
              </select>
              <select
                aria-label="Type"
                value={draft.type}
                onChange={(e) => setDraft({ ...draft, type: e.target.value as MoneySourceType })}
                className={field}
              >
                {TYPES.map((t) => (
                  <option key={t} value={t}>
                    {MONEY_SOURCE_TYPE_LABELS[t]}
                  </option>
                ))}
              </select>
              <input
                type="text"
                aria-label="Name"
                placeholder="Name, for example Everyday account"
                value={draft.name}
                onChange={(e) => setDraft({ ...draft, name: e.target.value })}
                className={`${field} min-w-0 flex-1`}
              />
            </div>
            <div className="flex gap-2">
              <button
                type="button"
                disabled={busy || !draft.pkg}
                onClick={() => void saveDraft()}
                className={button}
              >
                Add source
              </button>
              <button
                type="button"
                onClick={() => setDraft(null)}
                className="cursor-pointer text-[11px] text-text-muted hover:text-text-strong"
              >
                Cancel
              </button>
            </div>
          </div>
        )}

        {phoneEmpty && pcApps.length > 0 && (
          <div className="border-t border-ink-700 pt-3">
            <p className="text-xs text-text-muted">
              Choose Money apps on the phone, or copy the ones set on this PC.
            </p>
            {canCopy ? (
              <button
                type="button"
                disabled={busy}
                onClick={() => void copy()}
                className={`${button} mt-2`}
              >
                Copy from this PC
              </button>
            ) : (
              <p className="mt-1 text-[11px] text-text-muted">
                Copying needs &quot;May manage settings&quot; for this PC, turned on on the phone.
              </p>
            )}
          </div>
        )}

        {mixed && (
          <div className="border-t border-ink-700 pt-3">
            <p className="text-xs text-status-warning">
              This PC still reads {apps(pcOnly.length)} that the phone does not. A transfer
              between those and the phone&apos;s apps cannot be matched, so both sides count.
            </p>
            {editable && (
              <button
                type="button"
                disabled={busy}
                onClick={() => void copy()}
                className={`${button} mt-2`}
              >
                Add these apps to the phone
              </button>
            )}
          </div>
        )}

        {reportLines && (
          <div role="status" className="space-y-0.5 text-xs text-text">
            {reportLines.map((l) => (
              <p key={l}>{l}</p>
            ))}
          </div>
        )}

        {error && (
          <div
            role="alert"
            className="rounded-lg border border-status-danger/40 bg-status-danger-bg px-3 py-2 text-xs text-status-danger"
          >
            {error}
          </div>
        )}
      </div>
    </section>
  );
}
