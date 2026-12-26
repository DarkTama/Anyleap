import { invoke } from "@tauri-apps/api/core";

/**
 * Reconnect a saved wireless phone after an adb "device not found/offline" error; true when it
 * is back. Rust decides (`phone_reconnect.rs`), and also checks the saved phones every 15 s.
 */
export async function reportDeviceError(err: unknown, serialHint?: string | null): Promise<boolean> {
  const message = err instanceof Error ? `${err.name}: ${err.message}` : String(err ?? "");
  try {
    return (await invoke<boolean>("report_device_error", { message, serialHint: serialHint ?? null })) === true;
  } catch {
    return false;
  }
}
