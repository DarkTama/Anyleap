/** SPEC-37: the screen layout the user chose, per Linked PC and monitor arrangement. */
import type { EdgeSide, MonitorDisplay, Point } from "@/types/kvm";
import { computeSeams, hasMonitorOverlap } from "@/components/computers/topologyLayout";

const KEY = "anyleap_kvm_layouts";
const MAX_PER_PC = 8;

interface SavedLayout {
  main: string;
  peer: string;
  x: number;
  y: number;
  side: EdgeSide;
}

/** Geometry only: Windows may renumber display device names after a restart. */
function signature(monitors: MonitorDisplay[]): string {
  return monitors
    .map((m) => `${m.x},${m.y},${m.width}x${m.height}`)
    .sort()
    .join("|");
}

function isEntry(e: unknown): e is SavedLayout {
  const v = e as SavedLayout | null;
  return (
    !!v &&
    typeof v.main === "string" &&
    typeof v.peer === "string" &&
    Number.isInteger(v.x) &&
    Number.isInteger(v.y) &&
    ["left", "right", "top", "bottom"].includes(v.side)
  );
}

/** Per PC, most recently used first. Bad entries are dropped one by one. */
function load(): Record<string, SavedLayout[]> {
  const out: Record<string, SavedLayout[]> = {};
  try {
    const raw: unknown = JSON.parse(localStorage.getItem(KEY) ?? "{}");
    if (!raw || typeof raw !== "object" || Array.isArray(raw)) return out;
    for (const [id, list] of Object.entries(raw)) {
      if (Array.isArray(list)) out[id] = list.filter(isEntry);
    }
  } catch {}
  return out;
}

function store(data: Record<string, SavedLayout[]>) {
  try {
    localStorage.setItem(KEY, JSON.stringify(data));
  } catch {}
}

function usable(main: MonitorDisplay[], peer: MonitorDisplay[], origin: Point): boolean {
  return !hasMonitorOverlap(main, peer, origin) && computeSeams(main, peer, origin).length > 0;
}

export function saveLayout(
  peerId: string,
  main: MonitorDisplay[],
  peer: MonitorDisplay[],
  origin: Point,
  side: EdgeSide
) {
  if (!main.length || !peer.length || !usable(main, peer, origin)) return;
  const data = load();
  const entry = { main: signature(main), peer: signature(peer), x: origin.x, y: origin.y, side };
  const others = (data[peerId] ?? []).filter((e) => e.main !== entry.main || e.peer !== entry.peer);
  data[peerId] = [entry, ...others].slice(0, MAX_PER_PC);
  store(data);
}

/** The saved layout for exactly these monitors, if it is still valid. */
export function applySavedLayout(
  peerId: string,
  main: MonitorDisplay[],
  peer: MonitorDisplay[]
): { origin: Point; side: EdgeSide } | null {
  if (!main.length || !peer.length) return null;
  const data = load();
  const list = data[peerId] ?? [];
  const mainSig = signature(main);
  const peerSig = signature(peer);
  const hit = list.find((e) => e.main === mainSig && e.peer === peerSig);
  if (!hit || !usable(main, peer, hit)) return null;
  data[peerId] = [hit, ...list.filter((e) => e !== hit)];
  store(data);
  return { origin: { x: hit.x, y: hit.y }, side: hit.side };
}

export function forgetLayouts(peerId: string) {
  const data = load();
  delete data[peerId];
  store(data);
}
