import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Check,
  ExternalLink,
  Grid3x3,
  List,
  Pin,
  PinOff,
  RefreshCw,
  Search,
} from "lucide-react";
import {
  phoneGetPinnedApps,
  phoneListApps,
  phoneOpenApp,
  onPhoneLinkMedia,
  phoneAppIcon,
  phoneSetAppPinned,
} from "@/services/phoneHubService";
import {
  COMPANION_NAMES_NOTE,
  NO_ADB_OPEN,
  createIconLoader,
  isCompanionOnly,
} from "@/lib/appIcons";
import { describeOpenApp } from "@/lib/openApp";
import { logActivity } from "@/stores/activityStore";
import type { PhoneApp } from "@/types/phone";

const icons = createIconLoader((s, p) => phoneAppIcon(s, p));

/** The icon from the Companion, asked for only once the row is in view; the letter until then. */
function AppIcon({
  serial,
  app,
  size,
  retry,
}: {
  serial: string;
  app: PhoneApp;
  size: string;
  retry: number;
}) {
  const name = app.label || app.package;
  const [src, setSrc] = useState<string | null>(icons.cached(serial, app.package) ?? null);
  const box = useRef<HTMLSpanElement>(null);
  useEffect(() => {
    if (src) return;
    let gone = false;
    const ask = () =>
      void icons.load(serial, app.package).then((i) => !gone && i && setSrc(i));
    if (typeof IntersectionObserver === "undefined" || !box.current) {
      ask();
      return () => {
        gone = true;
      };
    }
    const seen = new IntersectionObserver((e) => {
      if (e.some((x) => x.isIntersecting)) {
        seen.disconnect();
        ask();
      }
    });
    seen.observe(box.current);
    return () => {
      gone = true;
      seen.disconnect();
    };
  }, [serial, app.package, src, retry]);
  return (
    <span
      ref={box}
      className={`flex ${size} shrink-0 items-center justify-center overflow-hidden rounded-lg border border-ink-700 bg-ink-800 text-[13px] font-bold text-text-strong`}
    >
      {src ? (
        <img src={src} alt="" className="h-full w-full object-cover" />
      ) : (
        (name[0] || "?").toUpperCase()
      )}
    </span>
  );
}

interface AppsViewProps {
  serial: string;
}

export function AppsView({ serial }: AppsViewProps) {
  const noAdb = isCompanionOnly(serial);
  // The Companion connecting (or its photo mode changing) is told by this event: icons that
  // were missed are asked for again.
  const [iconRetry, setIconRetry] = useState(0);
  useEffect(() => {
    let gone = false;
    let un: (() => void) | null = null;
    onPhoneLinkMedia(() => setIconRetry((n) => n + 1))
      .then((f) => (gone ? f() : (un = f)))
      .catch(() => {});
    return () => {
      gone = true;
      un?.();
    };
  }, []);
  const [apps, setApps] = useState<PhoneApp[]>([]);
  const [loading, setLoading] = useState<boolean>(true);
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [scope, setScope] = useState<"user" | "system">("user");
  const [viewMode, setViewMode] = useState<"list" | "grid">("list");
  const [openingPkg, setOpeningPkg] = useState<string | null>(null);
  const [statusMsg, setStatusMsg] = useState<string | null>(null);
  const [pinned, setPinned] = useState<string[]>([]);

  const loadApps = useCallback(
    async (refresh: boolean) => {
      setLoading(true);
      setError(null);
      try {
        const list = await phoneListApps(serial, refresh);
        const sorted = [...list].sort((a, b) =>
          (a.label || a.package).localeCompare(b.label || b.package),
        );
        setApps(sorted);
        // Pruning of uninstalled pins is persisted by the backend on refresh; re-read it.
        try {
          setPinned(await phoneGetPinnedApps(serial));
        } catch {
          /* pins are optional; keep current state */
        }
        if (refresh) {
          setStatusMsg("App list refreshed from the phone");
        }
      } catch (e) {
        setError(String(e));
      } finally {
        setLoading(false);
      }
    },
    [serial],
  );

  useEffect(() => {
    setQuery("");
    setStatusMsg(null);
    setPinned([]);
    void loadApps(false);
  }, [loadApps]);

  const userCount = useMemo(() => apps.filter((a) => !a.system).length, [apps]);
  const systemCount = useMemo(() => apps.filter((a) => a.system).length, [apps]);

  const scopedApps = useMemo(
    () => apps.filter((a) => a.system === (scope === "system")),
    [apps, scope],
  );

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return scopedApps;
    return scopedApps.filter(
      (a) =>
        a.label.toLowerCase().includes(q) || a.package.toLowerCase().includes(q),
    );
  }, [scopedApps, query]);

  const pinnedSet = useMemo(() => new Set(pinned), [pinned]);

  const pinnedApps = useMemo(() => {
    const q = query.trim().toLowerCase();
    return apps
      .filter((a) => pinnedSet.has(a.package))
      .filter(
        (a) =>
          !q ||
          a.label.toLowerCase().includes(q) ||
          a.package.toLowerCase().includes(q),
      );
  }, [apps, pinnedSet, query]);

  async function handleTogglePin(app: PhoneApp) {
    const next = !pinnedSet.has(app.package);
    const previous = pinned;
    setPinned(
      next
        ? [...previous.filter((p) => p !== app.package), app.package]
        : previous.filter((p) => p !== app.package),
    );
    try {
      setPinned(await phoneSetAppPinned(serial, app.package, next));
    } catch (e) {
      setPinned(previous);
      setError(String(e));
    }
  }

  async function handleOpen(app: PhoneApp) {
    setOpeningPkg(app.package);
    setError(null);
    const name = app.label || app.package;
    setStatusMsg(`Opening ${name}…`);
    try {
      const res = await phoneOpenApp(serial, app.package);
      const msg = describeOpenApp(name, res?.outcome);
      setStatusMsg(msg);
      logActivity({
        kind: "app",
        title: msg,
        detail: app.package,
      });
    } catch (e) {
      setError(String(e));
    } finally {
      setTimeout(() => {
        setOpeningPkg((prev) => (prev === app.package ? null : prev));
      }, 1200);
    }
  }

  return (
    <div className="flex flex-1 flex-col overflow-hidden">
      {/* Toolbar */}
      <div className="flex flex-wrap items-center gap-3 border-b border-ink-700 bg-ink-900 px-4 py-2.5">
        <div className="relative w-[260px]">
          <Search className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-text" />
          <label htmlFor="apps-search" className="sr-only">
            Search apps
          </label>
          <input
            id="apps-search"
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Search apps by name or package"
            autoComplete="off"
            className="w-full rounded-lg border border-ink-700 bg-ink-950 py-1.5 pl-8 pr-3 text-xs text-text-strong placeholder:text-text-muted transition-[border-color] duration-150 ease-out focus:border-gold-400 focus:outline-none"
          />
        </div>

        <div
          role="group"
          aria-label="App type"
          className="inline-flex items-center gap-0.5 rounded-lg border border-ink-700 bg-ink-950 p-0.5"
        >
          <button
            type="button"
            aria-pressed={scope === "user"}
            onClick={() => setScope("user")}
            className={`btn-tactile inline-flex items-center gap-1.5 rounded-md px-3 py-1 text-xs font-medium cursor-pointer ${
              scope === "user"
                ? "bg-ink-800 text-gold-400"
                : "text-text-muted hover:text-text-strong"
            }`}
          >
            User apps <span className="font-mono">{userCount}</span>
          </button>
          <button
            type="button"
            aria-pressed={scope === "system"}
            onClick={() => setScope("system")}
            className={`btn-tactile inline-flex items-center gap-1.5 rounded-md px-3 py-1 text-xs font-medium cursor-pointer ${
              scope === "system"
                ? "bg-ink-800 text-gold-400"
                : "text-text-muted hover:text-text-strong"
            }`}
          >
            System apps <span className="font-mono">{systemCount}</span>
          </button>
        </div>

        <div className="flex-1" />

        <div
          role="group"
          aria-label="Layout"
          className="inline-flex items-center gap-0.5 rounded-lg border border-ink-700 bg-ink-950 p-0.5"
        >
          <button
            type="button"
            aria-pressed={viewMode === "list"}
            onClick={() => setViewMode("list")}
            className={`btn-tactile inline-flex items-center gap-1.5 rounded-md px-2.5 py-1 text-xs font-medium cursor-pointer ${
              viewMode === "list"
                ? "bg-ink-800 text-gold-400"
                : "text-text-muted hover:text-text-strong"
            }`}
          >
            <List className="h-3.5 w-3.5" />
            List
          </button>
          <button
            type="button"
            aria-pressed={viewMode === "grid"}
            onClick={() => setViewMode("grid")}
            className={`btn-tactile inline-flex items-center gap-1.5 rounded-md px-2.5 py-1 text-xs font-medium cursor-pointer ${
              viewMode === "grid"
                ? "bg-ink-800 text-gold-400"
                : "text-text-muted hover:text-text-strong"
            }`}
          >
            <Grid3x3 className="h-3.5 w-3.5" />
            Grid
          </button>
        </div>

        <button
          type="button"
          disabled={loading}
          onClick={() => void loadApps(true)}
          className="btn-tactile inline-flex items-center gap-1.5 rounded-lg border border-ink-700 bg-ink-800 px-2.5 py-1 text-xs font-medium text-text hover:border-text-muted hover:text-text-strong disabled:opacity-50 cursor-pointer"
        >
          <RefreshCw className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`} />
          Refresh list
        </button>
      </div>

      {error && (
        <div
          role="alert"
          className="border-b border-status-danger/40 bg-status-danger-bg px-4 py-2 text-xs text-status-danger"
        >
          {error}
        </div>
      )}

      <div className="flex-1 overflow-y-auto p-4 pt-2.5">
        <div className="mb-2 flex items-center justify-between text-xs text-text-muted">
          <span role="status">
            {loading
              ? "Loading apps…"
              : filtered.length > 0
                ? `Showing ${filtered.length} of ${scopedApps.length} ${scope} apps`
                : ""}
          </span>
          {statusMsg && <span className="text-gold-400">{statusMsg}</span>}
          {noAdb && (
            <span data-testid="apps-companion-note">
              {NO_ADB_OPEN}. {COMPANION_NAMES_NOTE}
            </span>
          )}
        </div>

        {pinnedApps.length > 0 && (
          <section aria-label="Pinned apps" className="mb-4">
            <h2 className="mb-2 flex items-center gap-1.5 text-xs font-semibold text-text-strong">
              <Pin className="h-3 w-3 text-gold-400" />
              Pinned <span className="font-mono text-text-muted">{pinnedApps.length}</span>
            </h2>
            <AppCollection
              apps={pinnedApps}
              viewMode={viewMode}
              pinnedSet={pinnedSet}
              openingPkg={openingPkg}
              serial={serial}
              noAdb={noAdb}
              iconRetry={iconRetry}
              onOpen={(a) => void handleOpen(a)}
              onTogglePin={(a) => void handleTogglePin(a)}
            />
          </section>
        )}

        {pinnedApps.length > 0 && (
          <h2 className="mb-2 text-xs font-semibold text-text-strong">
            {scope === "system" ? "System apps" : "User apps"}
          </h2>
        )}

        {!loading && filtered.length === 0 ? (
          <div className="flex flex-col items-center justify-center rounded-xl border border-dashed border-ink-700 p-8 text-center">
            <Search className="mb-2 h-10 w-10 text-ink-700" />
            <h2 className="text-sm font-semibold text-text-strong">
              {query.trim()
                ? `No apps match “${query.trim()}”`
                : `No ${scope} apps found`}
            </h2>
            <p className="mt-1 max-w-md text-xs text-text">
              {query.trim()
                ? "Check the spelling, or switch between User and System apps."
                : "Try refreshing the app list from the phone."}
            </p>
            {query.trim() && (
              <button
                type="button"
                onClick={() => setQuery("")}
                className="btn-tactile mt-3 rounded-lg border border-ink-700 bg-ink-800 px-3 py-1.5 text-xs font-medium text-text-strong hover:border-text-muted cursor-pointer"
              >
                Clear search
              </button>
            )}
          </div>
        ) : (
          <AppCollection
            apps={filtered}
            viewMode={viewMode}
            pinnedSet={pinnedSet}
            openingPkg={openingPkg}
            serial={serial}
            noAdb={noAdb}
            iconRetry={iconRetry}
            onOpen={(a) => void handleOpen(a)}
            onTogglePin={(a) => void handleTogglePin(a)}
          />
        )}
      </div>
    </div>
  );
}

interface AppCollectionProps {
  apps: PhoneApp[];
  viewMode: "list" | "grid";
  pinnedSet: Set<string>;
  openingPkg: string | null;
  serial: string;
  noAdb: boolean;
  iconRetry: number;
  onOpen: (app: PhoneApp) => void;
  onTogglePin: (app: PhoneApp) => void;
}

function PinButton({
  app,
  pinned,
  onTogglePin,
  className,
}: {
  app: PhoneApp;
  pinned: boolean;
  onTogglePin: (app: PhoneApp) => void;
  className?: string;
}) {
  const name = app.label || app.package;
  const Icon = pinned ? PinOff : Pin;
  return (
    <button
      type="button"
      aria-label={`${pinned ? "Unpin" : "Pin"} ${name}`}
      aria-pressed={pinned}
      title={pinned ? "Unpin" : "Pin to top"}
      onClick={() => onTogglePin(app)}
      className={`btn-tactile inline-flex shrink-0 items-center justify-center rounded-md border border-ink-700 bg-ink-800 p-1 hover:border-text-muted hover:text-text-strong cursor-pointer ${
        pinned ? "text-gold-400" : "text-text"
      } ${className ?? ""}`}
    >
      <Icon className="h-3 w-3" />
    </button>
  );
}

function OpenButtonContent({ isOpening }: { isOpening: boolean }) {
  return isOpening ? (
    <>
      <Check className="h-3 w-3 text-status-success" />
      Opening…
    </>
  ) : (
    <>
      <ExternalLink className="h-3 w-3" />
      Open
    </>
  );
}

function AppCollection({
  apps,
  viewMode,
  pinnedSet,
  openingPkg,
  serial,
  noAdb,
  iconRetry,
  onOpen,
  onTogglePin,
}: AppCollectionProps) {
  if (viewMode === "list") {
    return (
      <ul className="overflow-hidden rounded-xl border border-ink-700 bg-ink-900 divide-y divide-ink-700">
        {apps.map((app) => {
          const name = app.label || app.package;
          const isOpening = openingPkg === app.package;
          return (
            <li key={app.package} className="flex items-center gap-3 px-3.5 py-2">
              <AppIcon serial={serial} app={app} size="h-8 w-8" retry={iconRetry} />
              <span className="min-w-0 flex-1">
                <span className="block truncate text-xs font-semibold text-text-strong">
                  {name}
                </span>
                <span className="block truncate font-mono text-[11px] text-text-muted">
                  {app.package}
                </span>
              </span>
              {app.system && (
                <span className="rounded border border-ink-700 bg-ink-800 px-1.5 py-0.5 font-mono text-[11px] text-text">
                  System
                </span>
              )}
              <PinButton
                app={app}
                pinned={pinnedSet.has(app.package)}
                onTogglePin={onTogglePin}
              />
              <button
                type="button"
                disabled={isOpening || noAdb}
                title={noAdb ? NO_ADB_OPEN : undefined}
                aria-label={`Open ${name}`}
                onClick={() => onOpen(app)}
                className="btn-tactile inline-flex shrink-0 items-center gap-1 rounded-md border border-ink-700 bg-ink-800 px-2 py-1 text-[11px] font-medium text-text hover:border-text-muted hover:text-text-strong disabled:opacity-50 cursor-pointer"
              >
                <OpenButtonContent isOpening={isOpening} />
              </button>
            </li>
          );
        })}
      </ul>
    );
  }
  return (
    <ul className="grid grid-cols-[repeat(auto-fill,minmax(168px,1fr))] gap-3">
      {apps.map((app) => {
        const name = app.label || app.package;
        const isOpening = openingPkg === app.package;
        return (
          <li
            key={app.package}
            className="flex min-w-0 flex-col items-start gap-2 rounded-xl border border-ink-700 bg-ink-900 p-3"
          >
            <div className="flex w-full items-center justify-between gap-2">
              <AppIcon serial={serial} app={app} size="h-9 w-9" retry={iconRetry} />
              <span className="flex items-center gap-1.5">
                {app.system && (
                  <span className="rounded border border-ink-700 bg-ink-800 px-1.5 py-0.5 font-mono text-[11px] text-text">
                    System
                  </span>
                )}
                <PinButton
                  app={app}
                  pinned={pinnedSet.has(app.package)}
                  onTogglePin={onTogglePin}
                />
              </span>
            </div>
            <span className="w-full truncate text-xs font-semibold text-text-strong">
              {name}
            </span>
            <span className="w-full truncate font-mono text-[11px] text-text-muted">
              {app.package}
            </span>
            <button
              type="button"
              disabled={isOpening || noAdb}
              title={noAdb ? NO_ADB_OPEN : undefined}
              aria-label={`Open ${name}`}
              onClick={() => onOpen(app)}
              className="btn-tactile inline-flex w-full items-center justify-center gap-1 rounded-md border border-ink-700 bg-ink-800 px-2 py-1 text-[11px] font-medium text-text hover:border-text-muted hover:text-text-strong disabled:opacity-50 cursor-pointer"
            >
              <OpenButtonContent isOpening={isOpening} />
            </button>
          </li>
        );
      })}
    </ul>
  );
}
