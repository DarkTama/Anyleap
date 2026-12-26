import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  DiscoveredPeer,
  KvmAudioStatePayload,
  KvmPrefs,
  KvmPrefsReply,
  KvmRawPrefs,
  KvmSettingsConfig,
  KvmSnapshot,
  KvmStatus,
  TopologyConfig,
  TrustedPeerInfo,
} from "@/types/kvm";
import type { TransferBarState } from "@/components/desktop/transferBarReducer";

export async function kvmGetStatus(): Promise<KvmStatus> {
  return await invoke<KvmStatus>("kvm_get_status");
}

export async function kvmPrefs(): Promise<KvmPrefsReply> {
  return await invoke<KvmPrefsReply>("kvm_prefs");
}

export async function kvmPrefsImport(raw: KvmRawPrefs): Promise<KvmPrefs> {
  return await invoke<KvmPrefs>("kvm_prefs_import", { raw });
}

export async function kvmUpdateSettings(patch: Partial<KvmSettingsConfig>): Promise<KvmPrefs> {
  return await invoke<KvmPrefs>("kvm_update_settings", { patch });
}

export async function kvmSetAllowControl(enabled: boolean): Promise<KvmStatus> {
  return await invoke<KvmStatus>("kvm_set_allow_control", { enabled });
}

export async function kvmListTrusted(): Promise<TrustedPeerInfo[]> {
  return await invoke<TrustedPeerInfo[]>("kvm_list_trusted");
}

export async function kvmStartServer(port = 4177): Promise<KvmStatus> {
  return await invoke<KvmStatus>("kvm_start_server", { port });
}

export async function kvmStopServer(): Promise<void> {
  return await invoke<void>("kvm_stop_server");
}

export async function kvmGetDiscoveredPeers(): Promise<DiscoveredPeer[]> {
  return await invoke<DiscoveredPeer[]>("kvm_get_discovered_peers");
}

/** The Link button. `false`: another link took over. */
export async function kvmLink(peer: DiscoveredPeer): Promise<boolean> {
  const { id, name, ip, port, screen_w = 0, screen_h = 0 } = peer;
  return await invoke<boolean>("kvm_link", {
    target: { id, name, ip, port, screen_w, screen_h },
  });
}

export async function kvmUnlink(): Promise<void> {
  return await invoke<void>("kvm_unlink");
}

export async function kvmSetAutoLink(computerId: string, enabled: boolean): Promise<void> {
  return await invoke<void>("kvm_set_auto_link", { computerId, enabled });
}

/** `userChoice`: the user placed the screens, so remember it. */
export async function kvmSetLayout(topology: TopologyConfig, userChoice: boolean): Promise<void> {
  return await invoke<void>("kvm_set_layout", { topology, userChoice });
}

export async function kvmState(): Promise<KvmSnapshot> {
  return await invoke<KvmSnapshot>("kvm_state");
}

export async function kvmSetPairingOpen(open: boolean): Promise<void> {
  return await invoke<void>("kvm_set_pairing_open", { open });
}

export async function kvmDismissLayoutNotice(): Promise<void> {
  return await invoke<void>("kvm_dismiss_layout_notice");
}

export async function kvmPairPeer(
  ip: string,
  port: number,
  pin: string
): Promise<void> {
  return await invoke<void>("kvm_pair_peer", { ip, port, pin });
}

export async function kvmForgetPeer(computerId: string): Promise<void> {
  return await invoke<void>("kvm_forget_peer", { computerId });
}

export async function kvmEmergencyRelease(): Promise<void> {
  return await invoke<void>("kvm_emergency_release");
}

export async function kvmSendFile(filePath: string): Promise<void> {
  return await invoke<void>("kvm_send_file", { filePath });
}

export async function kvmGetDebugLogPath(): Promise<string> {
  return await invoke<string>("kvm_get_debug_log_path");
}

export async function kvmOpenDebugLogFolder(): Promise<void> {
  return await invoke<void>("kvm_open_debug_log_folder");
}

export async function kvmDeleteDebugLogs(): Promise<number> {
  return await invoke<number>("kvm_delete_debug_logs");
}

export async function openAppDataFolder(): Promise<void> {
  return await invoke<void>("open_app_data_folder");
}

// --- SPEC-25a: Files & Pointer ---
export async function kvmCancelTransfer(id: string): Promise<void> {
  return await invoke<void>("kvm_cancel_transfer", { id });
}

export async function kvmFetchClip(offerId: string): Promise<void> {
  return await invoke<void>("kvm_fetch_clip", { offerId });
}

// --- SPEC-25b: Audio & Media Keys ---
export async function kvmGetAudioState(): Promise<KvmAudioStatePayload> {
  return await invoke<KvmAudioStatePayload>("kvm_get_audio_state");
}

// --- SPEC-25c: Session & Open on Linked PC ---
export async function kvmOpenUrlOnLinked(url: string): Promise<void> {
  return await invoke<void>("kvm_open_url_on_linked", { url });
}

export async function kvmOpenFileOnLinked(path: string): Promise<void> {
  return await invoke<void>("kvm_open_file_on_linked", { path });
}

// --- SPEC-25 Events ---
export function listenKvmAudioState(
  handler: (payload: KvmAudioStatePayload) => void
): Promise<UnlistenFn> {
  return listen<KvmAudioStatePayload>("kvm-audio-state", (e) =>
    handler(e.payload)
  );
}

export function listenOverlayBar(handler: (bar: TransferBarState) => void): Promise<UnlistenFn> {
  return listen<TransferBarState>("overlay-bar", (e) => handler(e.payload));
}

export async function overlayBarState(): Promise<TransferBarState> {
  return await invoke<TransferBarState>("overlay_bar_state");
}

export async function overlayBarDismissNotice(id: string): Promise<void> {
  return await invoke<void>("overlay_bar_dismiss_notice", { id });
}

export async function overlayBarDismissTransfer(id: string): Promise<void> {
  return await invoke<void>("overlay_bar_dismiss_transfer", { id });
}
