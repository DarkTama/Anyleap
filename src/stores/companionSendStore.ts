import { create } from "zustand";
import type { OutgoingFile, PhoneTransferEvent } from "@/lib/tauri";
import {
  applyTransfer,
  batchIsOver,
  batchSummary,
  isOver,
  mergeAnswer,
  type SendRow,
} from "@/lib/companionSend";
import { logActivity } from "@/stores/activityStore";

/**
 * What this PC is sending to phones over the Companion, kept by device so it is still there
 * when the Phone tab is left or the shown serial changes. One listener at app level feeds it.
 */
interface SendStore {
  rows: SendRow[];
  /** How many files each batch sends, once an event or an answer has told. */
  expected: Record<string, number>;
  logged: string[];
  errors: Record<string, string | null>;
  apply: (e: PhoneTransferEvent) => void;
  answered: (deviceId: string, files: OutgoingFile[]) => void;
  fail: (deviceId: string, message: string | null) => void;
  dismiss: (deviceId: string) => void;
}

const key = (deviceId: string, batch: number) => `${deviceId}:${batch}`;

/** Writes one Activity entry for each batch that is over and not yet written. */
function settle(state: Pick<SendStore, "rows" | "expected" | "logged">) {
  const logged = [...state.logged];
  const seen = new Set<string>();
  for (const r of state.rows) {
    const k = key(r.deviceId, r.batch);
    if (seen.has(k) || logged.includes(k)) continue;
    seen.add(k);
    const expected = state.expected[k];
    if (expected === undefined || !batchIsOver(state.rows, r.deviceId, r.batch, expected)) continue;
    logged.push(k);
    const mine = state.rows.filter((x) => x.deviceId === r.deviceId && x.batch === r.batch);
    const { title, detail } = batchSummary(mine);
    logActivity({ kind: "files", title, detail, deviceId: r.deviceId });
  }
  return logged;
}

export const useCompanionSendStore = create<SendStore>((set, get) => ({
  rows: [],
  expected: {},
  logged: [],
  errors: {},
  apply: (e) => {
    if (!e.outgoing) return;
    const rows = applyTransfer(get().rows, e);
    const expected = { ...get().expected, [key(e.deviceId, e.batch)]: e.count };
    set({ rows, expected, logged: settle({ rows, expected, logged: get().logged }) });
  },
  answered: (deviceId, files) => {
    const rows = mergeAnswer(get().rows, deviceId, files);
    const expected = { ...get().expected };
    for (const f of files) {
      expected[key(deviceId, f.batch)] = files.filter(
        (x) => x.batch === f.batch && !x.refused,
      ).length;
    }
    set({
      rows,
      expected,
      errors: { ...get().errors, [deviceId]: null },
      logged: settle({ rows, expected, logged: get().logged }),
    });
  },
  fail: (deviceId, message) => set({ errors: { ...get().errors, [deviceId]: message } }),
  dismiss: (deviceId) => {
    const rows = get().rows.filter((r) => r.deviceId !== deviceId || !isOver(r));
    set({ rows, errors: { ...get().errors, [deviceId]: null } });
  },
}));
