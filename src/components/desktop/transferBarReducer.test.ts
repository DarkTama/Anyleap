import { describe, it, expect } from "vitest";
import {
  formatTransferBytes,
  getTransferKindLabel,
  getVisibleTransfers,
  type TransferBarItem,
} from "./transferBarReducer";

// The rows and their times are Rust's: src-tauri/src/overlay/bar.rs.
describe("transfer bar words", () => {
  it("labels each kind and state", () => {
    expect(getTransferKindLabel("clip", "active")).toBe("Copying");
    expect(getTransferKindLabel("drag", "active")).toBe("Dragging");
    expect(getTransferKindLabel("open", "active")).toBe("Opening");
    expect(getTransferKindLabel("clip", "done")).toBe("Ready to paste");
    expect(getTransferKindLabel("open", "done")).toBe("Opened");
    expect(getTransferKindLabel("drag", "done")).toBe("Transferred");
    expect(getTransferKindLabel("drag", "failed")).toBe("Failed");
    expect(getTransferKindLabel("clip", "awaiting_fetch")).toBe("Large file");
    expect(getTransferKindLabel("clip", "cancelled")).toBe("Cancelled");
    expect(getTransferKindLabel("file", "done", "D:\\Incoming\\movie.mkv")).toBe("Saved");
    expect(getTransferKindLabel("clip", "done", "D:\\Incoming\\big.zip")).toBe("Saved");
  });

  it("formats transfer byte sizes into human-readable strings", () => {
    expect(formatTransferBytes(undefined)).toBe("");
    expect(formatTransferBytes(512)).toBe("512 B");
    expect(formatTransferBytes(2048)).toBe("2.0 KB");
    expect(formatTransferBytes(142.5 * 1024 * 1024)).toBe("142.5 MB");
    expect(formatTransferBytes(1.5 * 1024 * 1024 * 1024)).toBe("1.50 GB");
  });

  it("caps visible transfers at 3 and reports overflow count", () => {
    const rows = [1, 2, 3, 4, 5].map(
      (i): TransferBarItem => ({
        id: `t${i}`,
        kind: "clip",
        name: `file-${i}.txt`,
        pct: i * 10,
        status: "active",
      }),
    );
    const { visible, overflowCount } = getVisibleTransfers(rows);
    expect(visible.map((t) => t.id)).toEqual(["t1", "t2", "t3"]);
    expect(overflowCount).toBe(2);
  });
});
