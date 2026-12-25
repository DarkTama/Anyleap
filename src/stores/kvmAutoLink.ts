/** SPEC-37: state of "Link automatically". The dialling itself is in the KVM store. */

const KEY = "anyleap_kvm_auto_link";
const FIRST_RETRY_MS = 5_000;
const MAX_RETRY_MS = 60_000;
/** Both PCs may have it on: the one with the greater id lets the other dial first. */
const TIE_BREAK_MS = 5_000;

export interface AutoLinkPref {
  enabled: boolean;
  lastLinked: number;
}

export type AutoLinkPrefs = Record<string, AutoLinkPref>;

export function loadAutoLink(): AutoLinkPrefs {
  const out: AutoLinkPrefs = {};
  try {
    const raw: unknown = JSON.parse(localStorage.getItem(KEY) ?? "{}");
    if (!raw || typeof raw !== "object" || Array.isArray(raw)) return out;
    for (const [id, v] of Object.entries(raw)) {
      const p = v as Partial<AutoLinkPref> | null;
      if (p && typeof p.enabled === "boolean") {
        out[id] = { enabled: p.enabled, lastLinked: Number(p.lastLinked) || 0 };
      }
    }
  } catch {}
  return out;
}

export function saveAutoLink(prefs: AutoLinkPrefs) {
  try {
    localStorage.setItem(KEY, JSON.stringify(prefs));
  } catch {}
}

/** Memory only: all of it starts over when AnyLeap restarts. */
export const autoSession = {
  /** Unlinked by either user: no tries until Link is clicked. */
  unlinked: new Set<string>(),
  retry: new Map<string, { delay: number; at: number }>(),
  dueAt: new Map<string, number>(),
  trying: null as { id: string; ip: string; done: Promise<boolean> } | null,
  ticking: false,
  /** Bumped by a link by hand, which wins over a try under way. */
  manualSeq: 0,
  reset() {
    this.unlinked.clear();
    this.retry.clear();
    this.dueAt.clear();
    this.trying = null;
    this.ticking = false;
    this.manualSeq++;
  },
};

export function noteFailure(id: string, now: number) {
  const prev = autoSession.retry.get(id);
  const delay = prev ? Math.min(MAX_RETRY_MS, prev.delay * 2) : FIRST_RETRY_MS;
  autoSession.retry.set(id, { delay, at: now + delay });
}

/**
 * Which PC to dial now. `candidates` are enabled, paired and discovered, most
 * recently linked first.
 */
export function nextDial(candidates: string[], myId: string, now: number): string | null {
  for (const id of autoSession.dueAt.keys()) {
    if (!candidates.includes(id)) autoSession.dueAt.delete(id);
  }
  const id = candidates.find((c) => now >= (autoSession.retry.get(c)?.at ?? 0));
  if (!id) return null;
  if (myId > id) {
    const due = autoSession.dueAt.get(id) ?? now + TIE_BREAK_MS;
    autoSession.dueAt.set(id, due);
    if (now < due) return null;
  }
  autoSession.dueAt.delete(id);
  return id;
}
