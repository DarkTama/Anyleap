import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { OpenAppResult } from "@/lib/types";
import type { NotificationStorageSettings } from "@/lib/notificationStorage";
import { resolveSelectedLaunchSettings, selectedPreset } from "@/lib/modeActions";
import type { GalleryState } from "@/lib/galleryState";
import type {
  ManualTx,
  Album,
  Conversation,
  CorrectionResult,
  DeleteResult,
  LiabilityResolveResult,
  MediaKind,
  MediaPage,
  MoneyVaultSnapshot,
  PhoneApp,
  PhoneAudioStateEvent,
  PhoneMessagesUpdatedEvent,
  PhoneNotificationsEvent,
  PhoneOverview,
  PhoneOverviewEvent,
  FlexSupport,
  StoredNotification,
  TxClassification,
  VaultStatus,
} from "@/types/phone";

/** Ask for the notification list the phone's Companion last sent, again. */
export const phoneRepublishNotifications = (serial: string) =>
  invoke<void>("phone_link_republish", { serial });

export const phoneFlexSupport = (serial: string) =>
  invoke<FlexSupport | null>("phone_flex_support", { serial });

export const phoneGetOverview = (serial: string) =>
  invoke<PhoneOverview>("phone_get_overview", { serial });

export const phoneListApps = (serial: string, refresh = false) =>
  invoke<PhoneApp[]>("phone_list_apps", { serial, refresh });

export const phoneGetPinnedApps = (serial: string) =>
  invoke<string[]>("phone_get_pinned_apps", { serial });

export const phoneSetAppPinned = (serial: string, packageName: string, pinned: boolean) =>
  invoke<string[]>("phone_set_app_pinned", { serial, package: packageName, pinned });

/** Opens in the running Flex/Mirror session, else a new window built from the Devices preset. */
export const phoneOpenApp = (serial: string, packageName: string) =>
  invoke<OpenAppResult>("phone_open_app", {
    serial,
    package: packageName,
    settings: resolveSelectedLaunchSettings(),
    preset: selectedPreset(),
  });

export const phoneGetConversations = (serial: string) =>
  invoke<Conversation[]>("phone_get_conversations", { serial });

export const phoneMarkConversationRead = (serial: string, key: string) =>
  invoke<void>("phone_mark_conversation_read", { serial, key });

export const phoneListAlbums = (serial: string) =>
  invoke<Album[]>("phone_list_albums", { serial });

export const phoneListMedia = (
  serial: string,
  kind: MediaKind,
  album: string | null,
  offset: number,
  limit: number,
) => invoke<MediaPage>("phone_list_media", { serial, kind, album, offset, limit });

export const phoneMediaThumbnail = (serial: string, id: string) =>
  invoke<string | null>("phone_media_thumbnail", { serial, id });

export const phoneOpenMedia = (serial: string, id: string) =>
  invoke<void>("phone_open_media", { serial, id });

/** Puts one item on the clipboard; `name` is what the copied file is called. */
export const phoneCopyMedia = (serial: string, id: string, name: string) =>
  invoke<void>("phone_copy_media", { serial, id, name });

/** Which road the Gallery takes for this phone and what the phone allows. */
export const phoneGalleryState = (serial: string) =>
  invoke<GalleryState>("phone_gallery_state", { serial });

/** Saves into `dest` (a folder) or the receive folder. */
export const phoneSaveMedia = (serial: string, id: string, dest: string | null) =>
  invoke<{ savedPath: string; fallbackFrom: string | null }>("phone_save_media", {
    serial,
    id,
    dest,
  });

export const phoneCancelMedia = (serial: string, id: string) =>
  invoke<boolean>("phone_cancel_media", { serial, id });

/** An app's icon from the Companion as a `data:` url, or null. */
export const phoneAppIcon = (serial: string, packageName: string) =>
  invoke<string | null>("phone_app_icon", { serial, package: packageName });

/** What the phone allows, or its list, changed. */
export const onPhoneLinkMedia = (cb: () => void): Promise<UnlistenFn> =>
  listen("phone-link-media", () => cb());

export interface MediaProgress {
  deviceId: string;
  id: string;
  state: "running" | "saved" | "failed" | "cancelled";
  done: number;
  size: number | null;
}

export const onPhoneLinkMediaProgress = (cb: (p: MediaProgress) => void): Promise<UnlistenFn> =>
  listen<MediaProgress>("phone-link-media-progress", (e) => cb(e.payload));

export const phoneAudioStart = (serial: string) =>
  invoke<void>("phone_audio_start", { serial });

export const phoneAudioStop = (serial: string) =>
  invoke<void>("phone_audio_stop", { serial });

export const onPhoneOverview = (cb: (payload: PhoneOverviewEvent) => void): Promise<UnlistenFn> =>
  listen<PhoneOverviewEvent>("phone-overview", (e) => cb(e.payload));

export const onPhoneNotifications = (
  cb: (payload: PhoneNotificationsEvent) => void,
): Promise<UnlistenFn> =>
  listen<PhoneNotificationsEvent>("phone-notifications", (e) => cb(e.payload));

export const onPhoneMessagesUpdated = (
  cb: (payload: PhoneMessagesUpdatedEvent) => void,
): Promise<UnlistenFn> =>
  listen<PhoneMessagesUpdatedEvent>("phone-messages-updated", (e) => cb(e.payload));

export const onPhoneAudioState = (
  cb: (payload: PhoneAudioStateEvent) => void,
): Promise<UnlistenFn> =>
  listen<PhoneAudioStateEvent>("phone-audio-state", (e) => cb(e.payload));

export const phoneSetNotificationStorageConfig = (
  config: NotificationStorageSettings,
) => invoke<VaultStatus>("phone_set_notification_storage_config", { config });

export const phoneGetVaultStatus = () =>
  invoke<VaultStatus>("phone_get_vault_status");

export const phoneGetSavedNotificationDevices = () =>
  invoke<string[]>("phone_get_saved_notification_devices");

/** The phones with saved notifications on this PC, whatever its own switch says. */
export const phoneGetSavedHistoryDevices = () =>
  invoke<string[]>("phone_get_saved_history_devices");

export const phoneGetSavedNotificationPackages = () =>
  invoke<string[]>("phone_get_saved_notification_packages");

export const phoneGetNotificationHistory = (
  hwSerial: string,
  limit = 200,
  beforeUnix?: number,
) =>
  invoke<StoredNotification[]>("phone_get_notification_history", {
    hwSerial,
    limit,
    beforeUnix: beforeUnix ?? null,
  });

export const phoneSetNotificationHidden = (dedupeId: string, hidden: boolean) =>
  invoke<void>("phone_set_notification_hidden", { dedupeId, hidden });

export const phoneDeleteAppNotificationData = (
  packageName: string,
  hwSerial?: string,
  deleteRules = false,
) =>
  invoke<DeleteResult>("phone_delete_app_notification_data", {
    package: packageName,
    hwSerial: hwSerial ?? null,
    deleteRules,
  });

export const phoneDeleteAllNotificationData = () =>
  invoke<DeleteResult>("phone_delete_all_notification_data");

/** What the Companion's Money sync looks like for the phone behind a serial. */
export interface PhoneMoneyStatus {
  state: "none" | "tooOld" | "notSent" | "waiting" | "synced" | "offline" | "noSources";
  phoneName: string | null;
  lastBatchMs: number | null;
  /** The phone has Money sources set up. */
  phoneHasSources: boolean;
  /** Apps the phone reads for Money; `null` until its settings are known. */
  sourceApps?: number | null;
  /** Corrections made on this PC that the phone has not taken yet. */
  pending: number;
  /** Rows only this PC has that can be added to the phone now. */
  older?: number;
  /** Rows only this PC has that the phone cannot take. */
  olderRefused?: number;
  /** They are being sent. */
  adding?: boolean;
  /** A transaction can be added, edited or deleted by hand. */
  canAdd?: boolean;
  /** Transactions added here that the phone refused, since the app started. */
  notAccepted?: number;
}

export const phoneLinkMoneyStatus = (serial: string) =>
  invoke<PhoneMoneyStatus>("phone_link_money_status", { serial });

/** Adds the rows only this PC has to the phone; rejects with what to tell the user. */
export const phoneLinkMoneyAdd = (serial: string) =>
  invoke<void>("phone_link_money_add", { serial });

/** Adds (empty id) or changes a transaction by hand; rejects with what to tell the user. */
export const phoneLinkMoneyPut = (serial: string, tx: ManualTx) =>
  invoke<void>("phone_link_money_put", { serial, tx });

export const phoneLinkMoneyRemove = (serial: string, id: string) =>
  invoke<void>("phone_link_money_remove", { serial, id });

/**
 * Something about the phone's Money changed: `"data"` when its rows in this PC's vault did,
 * `"link"` when the phone came or went. Latency samples are not a change.
 */
export const onPhoneLinkMoney = (cb: (what: "data" | "link") => void): Promise<UnlistenFn> =>
  Promise.all([
    listen("phone-link-money", () => cb("data")),
    listen<{ rttMs?: number | null }>("phone-link-status", (e) => {
      if (e.payload?.rttMs == null) cb("link");
    }),
  ]).then(([a, b]) => () => {
    a();
    b();
  });

export const phoneGetTransactions = (params?: {
  hwSerial?: string | null;
  currency?: string | null;
  fromMs?: number | null;
  toMs?: number | null;
}) =>
  invoke<MoneyVaultSnapshot>("phone_get_transactions", {
    hwSerial: params?.hwSerial ?? null,
    currency: params?.currency ?? null,
    fromMs: params?.fromMs ?? null,
    toMs: params?.toMs ?? null,
  });

export const phoneResolveLiabilityEvent = (
  eventId: string,
  linkedTxId: string | null,
  ignore: boolean,
) =>
  invoke<LiabilityResolveResult>("phone_resolve_liability_event", {
    eventId,
    linkedTxId,
    ignore,
  });

export const phoneApplyTransactionCorrection = (
  txId: string,
  classification: TxClassification | null,
  category: string | null = null,
  applyToSimilar = false,
) =>
  invoke<CorrectionResult>("phone_apply_transaction_correction", {
    txId,
    classification,
    category,
    applyToSimilar,
  });
