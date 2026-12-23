import { describe, expect, it } from "vitest";
import type { PhoneTransferEvent } from "@/lib/tauri";
import {
  applyTransfer,
  progressLine,
  receivedNotice,
  resultLine,
  routeDrop,
  rowsFor,
  whyText,
} from "./companionSend";

const ev = (over: Partial<PhoneTransferEvent>): PhoneTransferEvent => ({
  id: 1,
  deviceId: "d",
  outgoing: true,
  batch: 1,
  index: 0,
  count: 1,
  name: "a.txt",
  size: 10,
  state: "running",
  done: 0,
  why: null,
  ...over,
});

describe("routeDrop", () => {
  it("sends over the Companion when it can", () => {
    expect(routeDrop({ isFilesTab: false, canSend: true, adbSerial: "x" })).toBe("companion");
    expect(routeDrop({ isFilesTab: false, canSend: true, adbSerial: null })).toBe("companion");
  });
  it("keeps the Files tab on adb", () => {
    expect(routeDrop({ isFilesTab: true, canSend: true, adbSerial: "x" })).toBe("adb-folder");
  });
  it("falls back to adb, then to nothing", () => {
    expect(routeDrop({ isFilesTab: false, canSend: false, adbSerial: "x" })).toBe("adb");
    expect(routeDrop({ isFilesTab: false, canSend: false, adbSerial: null })).toBe("none");
  });
});

describe("send rows", () => {
  const rows = rowsFor([
    { id: 1, name: "a.txt", refused: null },
    { id: 2, name: "b.txt", refused: null },
    { id: 0, name: "dir", refused: "folder" },
  ]);

  it("shows progress and ignores incoming events", () => {
    const next = applyTransfer(rows, ev({ id: 1, done: 5 }));
    expect(progressLine(next, "Phone")).toBe("Sending 1 of 2 to Phone, a.txt");
    expect(applyTransfer(rows, ev({ id: 1, outgoing: false, state: "saved" }))).toBe(rows);
  });

  it("reports a partial failure per file", () => {
    let r = applyTransfer(rows, ev({ id: 1, state: "saved" }));
    r = applyTransfer(r, ev({ id: 2, state: "failed", why: "notAllowed" }));
    expect(progressLine(r, "Phone")).toBeNull();
    expect(resultLine(r)).toContain("1 file sent");
    expect(r.find((x) => x.id === 2)?.why).toBe("notAllowed");
    expect(whyText("notAllowed")).toBe("The phone did not take the files");
    expect(whyText("folder")).toMatch(/Folders cannot be sent/);
  });

  it("ends a cancelled file and does not revive it", () => {
    let r = applyTransfer(rows, ev({ id: 1, state: "cancelled" }));
    r = applyTransfer(r, ev({ id: 1, state: "running", done: 9 }));
    expect(r.find((x) => x.id === 1)?.state).toBe("cancelled");
  });
});

describe("receivedNotice", () => {
  const base = { phoneName: "Phone", folder: "C:/in", fallback: null };
  it("counts what was really saved", () => {
    const n = receivedNotice({ ...base, kind: "files", saved: 2, total: 3 });
    expect(n.title).toBe("2 of 3 files from Phone");
    expect(n.kind).toBe("files");
  });
  it("never carries the text", () => {
    const n = receivedNotice({ ...base, kind: "text", saved: 1, total: 1 });
    expect(n.kind).toBe("clipboard");
    expect(n.toast).toContain("clipboard");
  });
});
