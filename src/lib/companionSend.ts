import type { OutgoingFile, PhoneReceived, PhoneTransferEvent } from "@/lib/tauri";

/** Where a file dropped on the Phone tab goes. */
export type DropRoad = "companion" | "adb" | "adb-folder" | "none";

/**
 * The Companion takes a drop when it can send; on the Files tab a drop keeps going to the
 * folder shown there over `adb`; otherwise `adb` as before; otherwise nothing.
 */
export function routeDrop(opts: {
  isFilesTab: boolean;
  canSend: boolean;
  adbSerial: string | null;
}): DropRoad {
  if (opts.isFilesTab && opts.adbSerial) return "adb-folder";
  if (opts.canSend) return "companion";
  return opts.adbSerial ? "adb" : "none";
}

export interface SendRow {
  id: number;
  deviceId: string;
  batch: number;
  name: string;
  state: PhoneTransferEvent["state"];
  done: number;
  size: number | null;
  why: PhoneTransferEvent["why"] | "folder";
}

export const isOver = (r: SendRow) => r.state === "saved" || r.state === "failed" || r.state === "cancelled";

/** The row an event stands for: every outgoing event carries what a row needs. */
export function rowFromEvent(e: PhoneTransferEvent): SendRow {
  return {
    id: e.id,
    deviceId: e.deviceId,
    batch: e.batch,
    name: e.name ?? "",
    state: e.state,
    done: e.done,
    size: e.size,
    why: e.why,
  };
}

/** An event changes the row of its file, or makes it when this view has not heard of it yet.
 * Events for the other direction are ignored. */
export function applyTransfer(rows: SendRow[], e: PhoneTransferEvent): SendRow[] {
  if (!e.outgoing) return rows;
  if (!rows.some((r) => r.id === e.id)) return [...rows, rowFromEvent(e)];
  return rows.map((r) =>
    r.id === e.id
      ? {
          ...r,
          name: r.name || e.name || "",
          state: isOver(r) ? r.state : e.state,
          done: e.state === "running" ? e.done : r.done,
          size: e.size ?? r.size,
          why: e.state === "failed" ? e.why : r.why,
        }
      : r,
  );
}

/** What the command answered: a refused folder is over at once; a file the events already
 * told about keeps its row. */
export function mergeAnswer(
  rows: SendRow[],
  deviceId: string,
  files: OutgoingFile[],
): SendRow[] {
  const next = [...rows];
  files.forEach((f, i) => {
    if (f.refused) {
      next.push({
        id: -(f.batch * 1000 + i + 1),
        deviceId,
        batch: f.batch,
        name: f.name,
        state: "failed",
        done: 0,
        size: null,
        why: "folder",
      });
    } else if (!next.some((r) => r.id === f.id)) {
      next.push({
        id: f.id,
        deviceId,
        batch: f.batch,
        name: f.name,
        state: "waiting",
        done: 0,
        size: null,
        why: null,
      });
    }
  });
  return next;
}

/** Whether every file of a batch is known and over; `expected` counts the files sent (not folders). */
export function batchIsOver(rows: SendRow[], deviceId: string, batch: number, expected: number) {
  const mine = rows.filter((r) => r.deviceId === deviceId && r.batch === batch);
  const sendable = mine.filter((r) => r.why !== "folder");
  return sendable.length >= expected && mine.every(isOver);
}

/** One Activity entry for a finished batch: counts only. */
export function batchSummary(rows: SendRow[]): { title: string; detail?: string } {
  const sent = rows.filter((r) => r.state === "saved").length;
  const bad = rows.length - sent;
  const title =
    bad === 0
      ? `Sent ${sent} file(s) to phone`
      : `Sent ${sent} of ${rows.length} file(s) to phone`;
  return bad === 0 ? { title } : { title, detail: `${bad} not sent` };
}

export function whyText(why: SendRow["why"]): string {
  switch (why) {
    case "notAllowed":
      return "The phone did not take the files";
    case "noSpace":
      return "The phone has no free space";
    case "gone":
      return "The phone could not find a place for it";
    case "folder":
      return "Folders cannot be sent. Choose files";
    default:
      return "Not sent. Try again";
  }
}

/** The line while something is going: "Sending 2 of 5 to Phone, report.pdf". */
export function progressLine(rows: SendRow[], phone: string): string | null {
  const open = rows.filter((r) => !isOver(r));
  if (open.length === 0) return null;
  const current = open.find((r) => r.state === "running") ?? open[0];
  const total = rows.filter((r) => r.why !== "folder").length;
  const finished = rows.filter((r) => isOver(r) && r.why !== "folder").length;
  return `Sending ${Math.min(finished + 1, total)} of ${total} to ${phone}, ${current.name}`;
}

/** The headline when everything is over. */
export function resultLine(rows: SendRow[]): string | null {
  if (rows.length === 0 || rows.some((r) => !isOver(r))) return null;
  const sent = rows.filter((r) => r.state === "saved").length;
  const bad = rows.length - sent;
  const files = (n: number) => (n === 1 ? "1 file" : `${n} files`);
  if (bad === 0) return `${files(sent)} sent`;
  return sent === 0 ? `${files(bad)} not sent` : `${files(sent)} sent, ${bad} not sent`;
}

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

/** What the PC says when a batch from the phone is done. Never carries names or text. */
export function receivedNotice(e: {
  kind: "files" | "text";
  phoneName: string;
  saved: number;
  total: number;
  folder: string | null;
  fallback: string | null;
}): { kind: "files" | "clipboard"; title: string; toast: string } {
  if (e.kind === "text") {
    return {
      kind: "clipboard",
      title: `Text from ${e.phoneName} copied`,
      toast: `Text from ${e.phoneName} copied. It is on this PC's clipboard.`,
    };
  }
  const count =
    e.saved === e.total
      ? plural(e.saved, "file", "files")
      : `${e.saved} of ${plural(e.total, "file", "files")}`;
  const title = `${count} from ${e.phoneName}`;
  const where = e.folder ? ` Saved in ${e.folder}` : "";
  const fallback = e.fallback ? ` ${e.fallback}` : "";
  return { kind: "files", title, toast: `${title}.${where}${fallback}`.trim() };
}

/** What `announceReceived` needs from the app, so it can be tried without a window. */
export interface AnnounceIo {
  windowInSight: () => Promise<boolean>;
  notify: (title: string, body: string) => Promise<void>;
  toast: (text: string, open?: string) => void;
  log: (kind: "files" | "clipboard", title: string) => void;
}

/** Tells the user what a phone sent: the toast and the Activity entry always; a system
 * notification too when the window is hidden or not in front. Counts only, never names. */
export async function announceReceived(e: PhoneReceived, io: AnnounceIo) {
  const note = receivedNotice(e);
  io.log(note.kind, note.title);
  io.toast(note.toast, e.kind === "files" ? (e.first ?? e.folder ?? undefined) : undefined);
  const inSight = await io.windowInSight().catch(() => true);
  if (!inSight) {
    const body =
      e.kind === "text"
        ? "It is on this PC's clipboard."
        : [e.folder ? `Saved in ${e.folder}` : "", e.fallback ?? ""].join(" ").trim();
    await io.notify(note.title, body).catch(() => {});
  }
}
