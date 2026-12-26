/** SPEC-38: the link settings live in a file that only Rust writes. */
import type { KvmPrefs, KvmRawPrefs } from "@/types/kvm";
import { kvmPrefs, kvmPrefsImport } from "@/services/kvmService";

const RESTORED = "Link settings were restored from an older copy.";

let loaded = false;
let loading: Promise<{ prefs: KvmPrefs; error: string | null }> | null = null;

export const kvmPrefsLoaded = () => loaded;

export function resetKvmPrefs() {
  loaded = false;
  loading = null;
}

/** The window's old storage, for the one carry-over. It is never written or removed. */
function oldValues(): KvmRawPrefs {
  const read = (name: string) => localStorage.getItem(`anyleap_kvm_${name}`);
  return {
    settings: read("settings"),
    allowControl: read("allow_control"),
    placement: read("placement"),
    autoLink: read("auto_link"),
    layouts: read("layouts"),
  };
}

async function load() {
  let reply = await kvmPrefs();
  const restored = reply.restored;
  let importError: string | null = null;
  if (!reply.prefs) {
    try {
      await kvmPrefsImport(oldValues());
    } catch (e) {
      importError = e instanceof Error ? e.message : String(e);
    }
    reply = await kvmPrefs();
  }
  const { prefs } = reply;
  if (!prefs) throw new Error(importError ?? "The link settings could not be loaded");
  loaded = true;
  return { prefs, error: importError ?? reply.startError ?? (restored ? RESTORED : null) };
}

/** `null` once the settings are in the window. */
export async function loadKvmPrefs() {
  if (loaded) return null;
  return (loading ??= load().finally(() => (loading = null)));
}
