import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  DiscoveredPeer,
  KvmAudioStatePayload,
  KvmContinuityNoticePayload,
  KvmStatus,
  KvmTransferProgressPayload,
  TopologyConfig,
  TrustedPeerInfo,
} from "@/types/kvm";

export async function kvmGetStatus(): Promise<KvmStatus> {
  return await invoke<KvmStatus>("kvm_get_status");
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

/** `expectedId` marks an automatic link: it gives way to a link made by hand. */
export async function kvmConnectPeer(ip: string, port = 4177, expectedId?: string): Promise<void> {
  return await invoke<void>("kvm_connect_peer", { ip, port, expectedId });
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

export async function kvmDisconnectPeer(): Promise<void> {
  return await invoke<void>("kvm_disconnect_peer");
}

export async function kvmUpdateTopology(
  topology: TopologyConfig
): Promise<void> {
  return await invoke<void>("kvm_update_topology", {
    topology,
  });
}

export async function kvmEmergencyRelease(): Promise<void> {
  return await invoke<void>("kvm_emergency_release");
}

export async function kvmSendFile(filePath: string): Promise<void> {
  return await invoke<void>("kvm_send_file", { filePath });
}

export async function kvmSetSyncSettings(
  text: boolean,
  image: boolean,
  files: boolean
): Promise<void> {
  return await invoke<void>("kvm_set_sync_settings", { text, image, files });
}

export async function kvmSetDebugLog(enabled: boolean): Promise<string> {
  return await invoke<string>("kvm_set_debug_log", { enabled });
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

export async function kvmDebugNote(text: string): Promise<void> {
  return await invoke<void>("kvm_debug_note", { text });
}

// --- SPEC-25a: Files & Pointer ---
export async function kvmSetFilesSettings(
  dragDrop: boolean,
  fileClipboard: boolean,
  stagingLimitMb: number,
  pointerScheme: boolean,
  clipPrefetchLimitMb = 100
): Promise<void> {
  return await invoke<void>("kvm_set_files_settings", {
    dragDrop,
    fileClipboard,
    stagingLimitMb,
    pointerScheme,
    clipPrefetchLimitMb,
  });
}

export async function kvmCancelTransfer(id: string): Promise<void> {
  return await invoke<void>("kvm_cancel_transfer", { id });
}

export async function kvmFetchClip(offerId: string): Promise<void> {
  return await invoke<void>("kvm_fetch_clip", { offerId });
}

// --- SPEC-25b: Audio & Media Keys ---
export async function kvmSetAudioSettings(
  audioBridge: boolean,
  audioVolume: number,
  mediaKeysFollowAudio: boolean,
  muteLinkedWhileBridging = true
): Promise<void> {
  return await invoke<void>("kvm_set_audio_settings", {
    audioBridge,
    audioVolume,
    mediaKeysFollowAudio,
    muteLinkedWhileBridging,
  });
}

export async function kvmGetAudioState(): Promise<KvmAudioStatePayload> {
  return await invoke<KvmAudioStatePayload>("kvm_get_audio_state");
}

// --- SPEC-25c: Session & Open on Linked PC ---
export async function kvmSetSessionSettings(
  lockTogether: boolean,
  sleepTogether: boolean,
  openOnLinkedMenu: boolean
): Promise<void> {
  return await invoke<void>("kvm_set_session_settings", {
    lockTogether,
    sleepTogether,
    openOnLinkedMenu,
  });
}

export async function kvmOpenUrlOnLinked(url: string): Promise<void> {
  return await invoke<void>("kvm_open_url_on_linked", { url });
}

export async function kvmOpenFileOnLinked(path: string): Promise<void> {
  return await invoke<void>("kvm_open_file_on_linked", { path });
}

// --- SPEC-25 Events ---
export function listenKvmTransferProgress(
  handler: (payload: KvmTransferProgressPayload) => void
): Promise<UnlistenFn> {
  return listen<KvmTransferProgressPayload>("kvm-transfer-progress", (e) =>
    handler(e.payload)
  );
}

export function listenKvmAudioState(
  handler: (payload: KvmAudioStatePayload) => void
): Promise<UnlistenFn> {
  return listen<KvmAudioStatePayload>("kvm-audio-state", (e) =>
    handler(e.payload)
  );
}

export function listenKvmContinuityNotice(
  handler: (payload: KvmContinuityNoticePayload) => void
): Promise<UnlistenFn> {
  return listen<KvmContinuityNoticePayload>("kvm-continuity-notice", (e) =>
    handler(e.payload)
  );
}
