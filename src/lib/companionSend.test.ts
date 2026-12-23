import { beforeEach, describe, expect, it, vi } from "vitest";
import { useCompanionSendStore } from "@/stores/companionSendStore";
import { useActivityStore } from "@/stores/activityStore";
import type { PhoneTransferEvent } from "@/lib/tauri";
import {
  applyTransfer,
  progressLine,
  receivedNotice,
  resultLine,
  routeDrop,
  mergeAnswer,
  announceReceived,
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
  const files = [
    { id: 1, batch: 5, name: "a.txt", refused: null },
    { id: 2, batch: 5, name: "b.txt", refused: null },
    { id: 0, batch: 5, name: "dir", refused: "folder" },
  ];
  const rows = mergeAnswer([], "d", files);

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

  it("makes the row from an event that comes before the command's answer", () => {
    // A small file is saved before the page knows its id.
    let r = applyTransfer([], ev({ id: 7, batch: 9, name: "tiny.txt", size: 3, state: "saved" }));
    expect(r).toHaveLength(1);
    expect(r[0]).toMatchObject({ id: 7, name: "tiny.txt", state: "saved", batch: 9 });
    // The answer then adds the others and leaves the finished row alone.
    r = mergeAnswer(r, "d", [
      { id: 7, batch: 9, name: "tiny.txt", refused: null },
      { id: 8, batch: 9, name: "big.bin", refused: null },
    ]);
    expect(r.map((x) => [x.id, x.state])).toEqual([
      [7, "saved"],
      [8, "waiting"],
    ]);
  });
});

describe("sends kept by device in the store", () => {
  beforeEach(() => {
    useCompanionSendStore.setState({ rows: [], expected: {}, logged: [], errors: {} });
    useActivityStore.setState({ activities: [] });
  });

  it("keeps rows and writes one Activity entry with counts when the batch is over", () => {
    const store = useCompanionSendStore.getState();
    // The first file is over before the answer comes.
    store.apply(ev({ id: 1, batch: 5, count: 2, state: "saved" }));
    expect(useActivityStore.getState().activities).toHaveLength(0);
    useCompanionSendStore.getState().answered("d", [
      { id: 1, batch: 5, name: "a.txt", refused: null },
      { id: 2, batch: 5, name: "b.txt", refused: null },
    ]);
    expect(useCompanionSendStore.getState().rows).toHaveLength(2);
    useCompanionSendStore.getState().apply(ev({ id: 2, batch: 5, count: 2, state: "failed", why: "failed" }));
    const entries = useActivityStore.getState().activities;
    expect(entries).toHaveLength(1);
    expect(entries[0].title).toBe("Sent 1 of 2 file(s) to phone");
    expect(entries[0].detail).toBe("1 not sent");
    // A late event of an over batch writes nothing more.
    useCompanionSendStore.getState().apply(ev({ id: 2, batch: 5, count: 2, state: "failed" }));
    expect(useActivityStore.getState().activities).toHaveLength(1);
  });

  it("keeps the rows of each phone apart and drops only what is over", () => {
    const s = useCompanionSendStore.getState();
    s.apply(ev({ id: 1, deviceId: "a", batch: 1, count: 1, state: "running" }));
    s.apply(ev({ id: 2, deviceId: "b", batch: 2, count: 1, state: "saved" }));
    useCompanionSendStore.getState().dismiss("a");
    useCompanionSendStore.getState().dismiss("b");
    expect(useCompanionSendStore.getState().rows.map((r) => r.id)).toEqual([1]);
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

describe("announceReceived", () => {
  const e = {
    deviceId: "d",
    phoneName: "Phone",
    kind: "files" as const,
    saved: 2,
    total: 2,
    folder: "C:/in",
    first: "C:/in/x.txt",
    fallback: null,
  };
  const io = (inSight: boolean) => ({
    windowInSight: vi.fn(async () => inSight),
    notify: vi.fn(async () => {}),
    toast: vi.fn(),
    log: vi.fn(),
  });

  it("only toasts when the window is in sight", async () => {
    const x = io(true);
    await announceReceived(e, x);
    expect(x.toast).toHaveBeenCalledOnce();
    expect(x.notify).not.toHaveBeenCalled();
  });

  it("also notifies, with counts and no names, when the window is hidden", async () => {
    const x = io(false);
    await announceReceived({ ...e, saved: 1, total: 3 }, x);
    expect(x.notify).toHaveBeenCalledWith("1 of 3 files from Phone", "Saved in C:/in");
    expect(JSON.stringify(x.notify.mock.calls)).not.toContain("x.txt");
  });

  it("says text is on the clipboard without showing it", async () => {
    const x = io(false);
    await announceReceived({ ...e, kind: "text", saved: 1, total: 1 }, x);
    expect(x.notify).toHaveBeenCalledWith("Text from Phone copied", "It is on this PC's clipboard.");
  });
});
