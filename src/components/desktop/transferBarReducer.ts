import type { TransferKind, TransferProgressState } from "@/types/kvm";

// The bar's rows, their times and their ends are Rust's (src-tauri/src/overlay/bar.rs);
// the window only shows them.
export const TRANSFER_CANCEL_FALLBACK_MS = 3_000;
export const TRANSFER_BAR_MAX_VISIBLE = 3;

export type TransferStatus = TransferProgressState;

export interface TransferBarItem {
  id: string;
  kind: TransferKind;
  name: string;
  pct: number;
  status: TransferStatus;
  sizeBytes?: number;
  savedPath?: string;
}

export interface TransferBarState {
  transfers: TransferBarItem[];
  notice: { id: string; text: string } | null;
}

export function getVisibleTransfers(
  transfers: TransferBarItem[],
  maxVisible = TRANSFER_BAR_MAX_VISIBLE,
): { visible: TransferBarItem[]; overflowCount: number } {
  const safeMax = Math.max(0, maxVisible);
  const visible = transfers.slice(0, safeMax);
  const overflowCount = Math.max(0, transfers.length - visible.length);
  return { visible, overflowCount };
}

export function getTransferKindLabel(
  kind: TransferKind,
  status: TransferStatus,
  savedPath?: string,
): string {
  if (status === "failed") return "Failed";
  if (status === "cancelled") return "Cancelled";
  if (status === "awaiting_fetch") return "Large file";
  if (status === "done") {
    if (savedPath) return "Saved";
    switch (kind) {
      case "clip":
        return "Ready to paste";
      case "open":
        return "Opened";
      case "drag":
        return "Transferred";
      case "file":
        return "Saved";
    }
  }
  switch (kind) {
    case "clip":
      return "Copying";
    case "drag":
      return "Dragging";
    case "open":
      return "Opening";
    case "file":
      return "Receiving";
  }
}

export function formatTransferBytes(bytes?: number): string {
  if (bytes === undefined || !Number.isFinite(bytes) || bytes < 0) {
    return "";
  }
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) {
    const kb = bytes / 1024;
    return `${kb.toFixed(kb < 10 ? 1 : 0)} KB`;
  }
  if (bytes < 1024 * 1024 * 1024) {
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  }
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}
