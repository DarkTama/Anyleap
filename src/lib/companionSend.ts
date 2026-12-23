import type { OutgoingFile, PhoneTransferEvent } from "@/lib/tauri";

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
  name: string;
  state: PhoneTransferEvent["state"];
  done: number;
  size: number | null;
  why: PhoneTransferEvent["why"] | "folder";
}

export const isOver = (r: SendRow) => r.state === "saved" || r.state === "failed" || r.state === "cancelled";

/** Rows for a command's answer: a refused folder is over at once. */
export function rowsFor(files: OutgoingFile[]): SendRow[] {
  return files.map((f, i) =>
    f.refused
      ? { id: -(i + 1), name: f.name, state: "failed", done: 0, size: null, why: "folder" }
      : { id: f.id, name: f.name, state: "waiting", done: 0, size: null, why: null },
  );
}

/** An event changes the row of its file, if this view knows it. Events for the other direction are ignored. */
export function applyTransfer(rows: SendRow[], e: PhoneTransferEvent): SendRow[] {
  if (!e.outgoing) return rows;
  return rows.map((r) =>
    r.id === e.id
      ? {
          ...r,
          state: isOver(r) ? r.state : e.state,
          done: e.state === "running" ? e.done : r.done,
          size: e.size ?? r.size,
          why: e.state === "failed" ? e.why : r.why,
        }
      : r,
  );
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
