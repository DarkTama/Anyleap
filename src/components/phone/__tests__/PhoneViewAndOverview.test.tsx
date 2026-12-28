import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "@/store/useAppStore";
import { usePhoneHubStore } from "@/stores/phoneHubStore";
import { DEFAULT_TRANSFER_FOLDERS } from "@/lib/transferFolders";
import { DEFAULT_NOTIFICATION_STORAGE } from "@/lib/notificationStorage";
import type { PhoneOverview } from "@/types/phone";

const mockPhoneFlexSupport = vi.fn<(serial: string) => Promise<string | null>>(() => Promise.resolve(null));
const mockRepublish = vi.fn((..._args: unknown[]) => Promise.resolve());
const mockPhoneGetOverview = vi.fn<(...args: unknown[]) => Promise<PhoneOverview>>((..._args: unknown[]) =>
  Promise.resolve({
    model: null,
    brand: null,
    androidVersion: null,
    securityPatch: null,
    battery: null,
    storage: null,
    ram: null,
    wifi: null,
    cellular: null,
    screen: null,
    uptimeSecs: null,
    updatedAtMs: 1000,
  }),
);
const mockPhoneGetConversations = vi.fn((..._args: unknown[]) => Promise.resolve([]));
const mockPhoneGetSavedNotificationDevices = vi.fn<() => Promise<string[]>>(() =>
  Promise.resolve([]),
);
const mockPhoneGetSavedHistoryDevices = vi.fn<() => Promise<string[]>>(() => Promise.resolve([]));
const mockPhoneGetNotificationHistory = vi.fn<(...args: unknown[]) => Promise<unknown[]>>(() =>
  Promise.resolve([]),
);
const mockPhoneLinkDnd = vi.fn<(...args: unknown[]) => Promise<unknown>>(() => Promise.resolve(null));
const mockCanSendFiles = vi.fn<(serial: string) => Promise<boolean>>(() => Promise.resolve(false));
const mockSendFiles = vi.fn<(...args: unknown[]) => Promise<unknown[]>>(() => Promise.resolve([]));

const EMPTY_MONEY = {
  transactions: [],
  liabilityEvents: [],
  subAccountNicknames: {},
  currencies: [],
  ruleWarnings: [],
};
const { mockPhoneGetTransactions, mockPhoneLinkMoneyStatus } = vi.hoisted(() => ({
  mockPhoneGetTransactions: vi.fn(),
  mockPhoneLinkMoneyStatus: vi.fn(),
}));

type DragEventPayload =
  | { type: "enter"; paths: string[] }
  | { type: "over" }
  | { type: "leave" }
  | { type: "drop"; paths: string[] };

let dragListeners: Array<(e: { payload: DragEventPayload }) => void> = [];
const mockOnDragDropEvent = vi.fn(
  async (cb: (e: { payload: DragEventPayload }) => void) => {
    dragListeners.push(cb);
    return () => {
      dragListeners = dragListeners.filter((x) => x !== cb);
    };
  },
);

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: mockOnDragDropEvent,
  }),
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(async () => null),
}));

vi.mock("@tauri-apps/plugin-opener", () => ({
  revealItemInDir: vi.fn(async () => {}),
}));

vi.mock("@tauri-apps/api/path", () => ({
  downloadDir: vi.fn(async () => "C:\\Downloads"),
}));

vi.mock("@/services/phoneHubService", () => ({
  phoneRepublishNotifications: (...args: unknown[]) => mockRepublish(...args),
  phoneGetOverview: (...args: unknown[]) => mockPhoneGetOverview(...args),
  phoneFlexSupport: (serial: string) => mockPhoneFlexSupport(serial),
  phoneGetConversations: (...args: unknown[]) => mockPhoneGetConversations(...args),
  phoneGetSavedNotificationDevices: () => mockPhoneGetSavedNotificationDevices(),
  phoneGetSavedHistoryDevices: () => mockPhoneGetSavedHistoryDevices(),
  phoneGetNotificationHistory: (...args: unknown[]) =>
    mockPhoneGetNotificationHistory(...args),
  phoneSetNotificationHidden: vi.fn(() => Promise.resolve()),
  phoneDeleteAllNotificationData: vi.fn(() => Promise.resolve({})),
  phoneOpenApp: vi.fn(() => Promise.resolve({})),
  onPhoneLinkMedia: vi.fn(() => Promise.resolve(() => {})),
  phoneGalleryState: vi.fn(() => Promise.resolve({ road: "off", mode: null })),
  onPhoneLinkMediaProgress: vi.fn(() => Promise.resolve(() => {})),
  phoneListAlbums: vi.fn(() => Promise.resolve([])),
  phoneListMedia: vi.fn(() => Promise.resolve({ items: [], total: 0 })),
  phoneMediaThumbnail: vi.fn(() => Promise.resolve(null)),
  phoneCancelMedia: vi.fn(() => Promise.resolve()),
  phoneCopyMedia: vi.fn(() => Promise.resolve()),
  phoneOpenMedia: vi.fn(() => Promise.resolve()),
  phoneSaveMedia: vi.fn(() => Promise.resolve([])),
  phoneListApps: vi.fn(() => Promise.reject(new Error("Waiting for the phone"))),
  phoneAudioStart: vi.fn(() => Promise.resolve()),
  phoneAudioStop: vi.fn(() => Promise.resolve()),
  onPhoneOverview: vi.fn(() => Promise.resolve(() => {})),
  onPhoneAudioState: vi.fn(() => Promise.resolve(() => {})),
  onPhoneMessagesUpdated: vi.fn(() => Promise.resolve(() => {})),
  onPhoneNotifications: vi.fn(() => Promise.resolve(() => {})),
  phoneGetTransactions: mockPhoneGetTransactions,
  onPhoneLinkMoney: vi.fn(() => Promise.resolve(() => {})),
  phoneLinkMoneyStatus: mockPhoneLinkMoneyStatus,
  phoneResolveLiabilityEvent: vi.fn(() => Promise.resolve({})),
  phoneApplyTransactionCorrection: vi.fn(() => Promise.resolve({})),
}));

vi.mock("@/lib/tauri", () => ({
  onFlexHomeState: vi.fn(async () => () => {}),
  phoneLinkDnd: (...args: unknown[]) => mockPhoneLinkDnd(...args),
  startMirror: vi.fn(() => Promise.resolve()),
  stopMirror: vi.fn(() => Promise.resolve()),
  phoneLinkCanSendFiles: (serial: string) => mockCanSendFiles(serial),
  phoneLinkSendFiles: (...args: unknown[]) => mockSendFiles(...args),
  phoneLinkCancelTransfer: vi.fn(() => Promise.resolve()),
  onPhoneLinkTransfer: vi.fn(() => Promise.resolve(() => {})),
}));

import { phoneGetTransactions } from "@/services/phoneHubService";
import { PhoneView, type PhoneSubTab } from "../PhoneView";
import { OverviewView } from "../OverviewView";

describe("PhoneView & OverviewView (SPEC-27b Task B2)", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    mockRepublish.mockClear();
    mockPhoneGetOverview.mockClear();
    mockPhoneGetConversations.mockClear();
    mockPhoneGetSavedNotificationDevices.mockReset();
    mockPhoneGetSavedNotificationDevices.mockResolvedValue([]);
    mockPhoneGetSavedHistoryDevices.mockReset();
    mockPhoneGetSavedHistoryDevices.mockResolvedValue([]);
    mockPhoneGetNotificationHistory.mockReset();
    mockPhoneGetNotificationHistory.mockResolvedValue([]);
    mockPhoneLinkDnd.mockReset();
    mockPhoneLinkDnd.mockResolvedValue(null);
    mockCanSendFiles.mockReset();
    mockCanSendFiles.mockResolvedValue(false);
    mockSendFiles.mockClear();
    mockPhoneGetTransactions.mockReset();
    mockPhoneGetTransactions.mockResolvedValue(EMPTY_MONEY);
    mockPhoneLinkMoneyStatus.mockReset();
    mockPhoneLinkMoneyStatus.mockRejectedValue(new Error("not asked here"));
    dragListeners = [];
    mockOnDragDropEvent.mockClear();
    usePhoneHubStore.getState().reset();
    useAppStore.getState().setNotificationStorage({
      ...DEFAULT_NOTIFICATION_STORAGE,
      largeIncomeThresholdByCurrency: {},
      perApp: {},
    });
    useAppStore.getState().setSavedDevices([]);
    useAppStore.getState().setTransferFolders({ ...DEFAULT_TRANSFER_FOLDERS });
    useAppStore.setState({
      devices: [
        {
          serial: "192.168.1.50:5555",
          state: "device",
          model: "Pixel 8",
          product: "shiba",
        },
      ],
      sessions: [],
    });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
  });

  const linkCompanion = () =>
    useAppStore.setState({
      devices: useAppStore.getState().devices.map((d) => ({
        ...d,
        companion: {
          deviceId: "abc",
          name: "Phone",
          connected: true,
          rttMs: null,
          debug: null,
          foreignAdb: false,
          linkQuestion: null,
        },
      })),
    });

  const renderPhone = async (subTab: PhoneSubTab, onSubTabChange = (_: PhoneSubTab) => {}) => {
    await act(async () => {
      root.render(
        <PhoneView
          subTab={subTab}
          onSubTabChange={onSubTabChange}
          selectedSerial="192.168.1.50:5555"
          onSelectSerial={() => {}}
          notifications={[]}
          onRefreshNotifications={() => {}}
        />,
      );
    });
  };

  it("asks for the pushed list and the overview on mount", async () => {
    linkCompanion();
    usePhoneHubStore.getState().applyConversations("192.168.1.50:5555", [
      {
        package: "app.example.chat",
        appLabel: "Chat",
        key: "k1",
        title: "Alex",
        isGroup: false,
        messages: [{ sender: "Alex", text: "Hey", timestampMs: 100 }],
        unread: 3,
      },
    ]);

    await act(async () => {
      root.render(
        <PhoneView
          subTab="overview"
          onSubTabChange={() => {}}
          selectedSerial="192.168.1.50:5555"
          onSelectSerial={() => {}}
          notifications={[]}
          onRefreshNotifications={() => {}}
        />,
      );
    });

    expect(mockRepublish).toHaveBeenCalledWith("192.168.1.50:5555");
    expect(mockPhoneGetOverview).toHaveBeenCalledWith("192.168.1.50:5555");
    expect(container.textContent).toContain("Overview");
    expect(container.textContent).toContain("Messages");
    expect(container.textContent).toContain("3");
    expect(container.textContent).toContain("Wireless");
  });

  it("offers a Companion-only phone its pushed sections, without adb controls", async () => {
    useAppStore.setState({
      devices: [
        {
          serial: "companion-abc",
          hw_serial: null,
          state: "companion",
          model: "Model",
          product: null,
        },
      ],
    });
    await act(async () => {
      root.render(
        <PhoneView
          // A tab saved by an older version.
          subTab={"files" as PhoneSubTab}
          onSubTabChange={() => {}}
          selectedSerial="companion-abc"
          onSelectSerial={() => {}}
          notifications={[]}
          onRefreshNotifications={() => {}}
        />,
      );
    });
    const nav = container.querySelector('nav[aria-label="Phone sections"]')!;
    expect(nav.textContent).toBe("PhoneOverviewMessagesNotificationsMoneyGalleryApps");
    expect(container.textContent).toContain("Battery");
    for (const adbOnly of ["Quick actions", "Mirror", "Audio only"]) {
      expect(container.textContent).not.toContain(adbOnly);
    }
    expect(mockPhoneGetConversations).toHaveBeenCalledWith("companion-abc");
  });

  it("opens Money for a phone never seen over adb, and does not call it offline", async () => {
    useAppStore.getState().setNotificationStorage({
      ...DEFAULT_NOTIFICATION_STORAGE,
      historyEnabled: true,
      perApp: {},
    });
    useAppStore.setState({
      devices: [
        {
          serial: "companion-abc",
          hw_serial: null,
          state: "companion",
          model: "Model",
          product: null,
        },
      ],
    });
    vi.mocked(phoneGetTransactions).mockResolvedValueOnce({
      currencies: ["USD"],
      transactions: [
        {
          id: "t1",
          dedupeId: "t1",
          hwSerial: "companion-abc",
          package: "com.example.bank",
          sourceId: "s1",
          appLabel: "Bank",
          sourceType: "bank",
          subAccount: null,
          direction: "out",
          amountMinor: 1000,
          scale: 2,
          currency: "USD",
          category: "other",
          classification: "normal",
          manualClassification: null,
          manualCategory: null,
          transferPairId: null,
          linkedLiabilityEventId: null,
          linkedLiabilitySourceId: null,
          linkedSubAccount: null,
          transferHint: null,
          similarityHash: null,
          statementDueMinor: null,
          statementDueUnix: null,
          timestampMs: Date.now(),
          ruleId: "r1",
        },
      ],
      liabilityEvents: [],
      subAccountNicknames: {},
      ruleWarnings: [],
    });
    await act(async () => {
      root.render(
        <PhoneView
          subTab="money"
          onSubTabChange={() => {}}
          selectedSerial="companion-abc"
          onSelectSerial={() => {}}
          notifications={[]}
          onRefreshNotifications={() => {}}
        />,
      );
    });
    await act(async () => void (await Promise.resolve()));
    expect(phoneGetTransactions).toHaveBeenCalledWith({ hwSerial: "companion-abc" });
    expect(container.textContent).not.toContain("Set up Money tracking");
    expect(container.textContent).not.toContain("Offline");
  });

  it("shows a Companion-only phone's notifications as live", async () => {
    useAppStore.setState({
      devices: [
        {
          serial: "companion-abc",
          hw_serial: null,
          state: "companion",
          model: "Model",
          product: null,
        },
      ],
    });
    await act(async () => {
      root.render(
        <PhoneView
          subTab="notifications"
          onSubTabChange={() => {}}
          selectedSerial="companion-abc"
          onSelectSerial={() => {}}
          notifications={[
            {
              key: "k1",
              package: "com.example.chat",
              appLabel: "Chat",
              title: "Sample title",
              text: "Sample body",
              postedUnix: Math.floor(Date.now() / 1000),
            },
          ]}
          onRefreshNotifications={() => {}}
        />,
      );
    });
    expect(container.textContent).toContain("Sample title");
    expect(container.textContent).not.toContain("Offline — showing saved history");
  });

  it("renders resolved overview data immediately on mount without waiting for poll tick", async () => {
    linkCompanion();
    mockPhoneGetOverview.mockResolvedValueOnce({
      model: "Pixel 8",
      brand: "Google",
      androidVersion: "14",
      securityPatch: "2026-10-01",
      battery: { level: 82, charging: false, tempC: 30, health: "good" },
      storage: null,
      ram: null,
      wifi: null,
      cellular: null,
      screen: "on",
      uptimeSecs: 3600,
      updatedAtMs: Date.now(),
    });

    await act(async () => {
      root.render(
        <PhoneView
          subTab="overview"
          onSubTabChange={() => {}}
          selectedSerial="192.168.1.50:5555"
          onSelectSerial={() => {}}
          notifications={[]}
          onRefreshNotifications={() => {}}
        />,
      );
    });

    expect(mockPhoneGetOverview).toHaveBeenCalledWith("192.168.1.50:5555");
    expect(container.textContent).toContain("Pixel 8");
    expect(container.textContent).toContain("82%");
  });

  it("shows what is known about Flex in the Device list", async () => {
    linkCompanion();
    mockPhoneFlexSupport.mockResolvedValueOnce("unsupported");
    mockPhoneGetOverview.mockResolvedValueOnce({
      model: "Phone X1",
      brand: null,
      androidVersion: "14",
      securityPatch: null,
      battery: null,
      storage: null,
      ram: null,
      wifi: null,
      cellular: null,
      screen: "on",
      uptimeSecs: null,
      updatedAtMs: Date.now(),
    });

    await act(async () => {
      root.render(
        <PhoneView
          subTab="overview"
          onSubTabChange={() => {}}
          selectedSerial="192.168.1.50:5555"
          onSelectSerial={() => {}}
          notifications={[]}
          onRefreshNotifications={() => {}}
        />,
      );
    });

    expect(container.textContent).toContain("FlexNot supported");
  });

  it("shows notification and muted app counts in Notifications page subtitle without duplicating toolbar text", async () => {
    usePhoneHubStore.getState().setMutedPackages(["app.example.games", "app.example.ads"]);

    await act(async () => {
      root.render(
        <PhoneView
          subTab="notifications"
          onSubTabChange={() => {}}
          selectedSerial="192.168.1.50:5555"
          onSelectSerial={() => {}}
          notifications={[
            {
              key: "k1",
              package: "app.example.chat",
              appLabel: "Chat",
              title: "Alex",
              text: "Hey",
              postedUnix: 100,
            },
          ]}
          onRefreshNotifications={() => {}}
        />,
      );
    });

    expect(container.textContent).toContain("1 notification · 2 apps muted");
    const matches = container.textContent?.match(/Companion · live/g) ?? [];
    expect(matches).toHaveLength(1);
  });

  it("renders em-dash for null leaves and the hidden Wi-Fi name, without radio switches", async () => {
    usePhoneHubStore.getState().applyOverview("192.168.1.50:5555", {
      model: "Work phone",
      brand: null,
      androidVersion: "12",
      securityPatch: null,
      battery: null,
      storage: null,
      ram: null,
      wifi: { ssid: null, signalLevel: 2 },
      cellular: null,
      screen: "off",
      uptimeSecs: null,
      updatedAtMs: 1000,
    });

    await act(async () => {
      root.render(<OverviewView serial="192.168.1.50:5555" />);
    });

    expect(container.textContent).toContain("Battery details unavailable.");
    expect(container.textContent).toContain("Wi-Fi (name hidden)");
    expect(container.textContent).toContain("—");
    expect(container.querySelectorAll('button[role="switch"]')).toHaveLength(0);
    expect(container.textContent).not.toContain("Bluetooth");
  });

  describe("Do Not Disturb switch", () => {
    const dndSwitches = () =>
      container.querySelectorAll('button[role="switch"][aria-label="Do Not Disturb"]');
    const renderOverview = async () => {
      await act(async () => {
        root.render(<OverviewView serial="192.168.1.50:5555" />);
      });
      await act(async () => void (await Promise.resolve()));
    };

    it("is not offered without a Companion", async () => {
      await renderOverview();
      expect(dndSwitches()).toHaveLength(0);
      expect(container.textContent).toContain("Quick actions");
    });

    it("is the card's one switch while the linked phone is connected", async () => {
      mockPhoneLinkDnd.mockResolvedValue({ on: false, canSet: true, connected: true });
      await renderOverview();
      expect(dndSwitches()).toHaveLength(1);
      expect(container.querySelector('[aria-labelledby="ov-companion-dnd"]')).not.toBeNull();
    });
  });

  it("sends a dropped file over the Companion only, never over adb", async () => {
    const view = (
      <PhoneView
        subTab="overview"
        onSubTabChange={() => {}}
        selectedSerial="192.168.1.50:5555"
        onSelectSerial={() => {}}
        notifications={[]}
        onRefreshNotifications={() => {}}
      />
    );
    await act(async () => root.render(view));
    expect(mockOnDragDropEvent).toHaveBeenCalledTimes(1);

    // No Companion that can take it: nothing is offered and nothing happens.
    await act(async () => {
      dragListeners[0]({ payload: { type: "enter", paths: ["C:\\a.txt"] } });
      dragListeners[0]({ payload: { type: "drop", paths: ["C:\\a.txt"] } });
    });
    expect(container.textContent).not.toContain("Drop files to send");
    expect(mockSendFiles).not.toHaveBeenCalled();

    mockCanSendFiles.mockResolvedValue(true);
    linkCompanion();
    await act(async () => root.unmount());
    root = createRoot(container);
    await act(async () => root.render(view));
    await act(async () => void (await Promise.resolve()));
    await act(async () => {
      dragListeners[0]({ payload: { type: "enter", paths: ["C:\\a.txt"] } });
    });
    expect(container.textContent).toContain("Drop files to send to the phone");
    await act(async () => {
      dragListeners[0]({ payload: { type: "drop", paths: ["C:\\a.txt"] } });
    });
    expect(mockSendFiles).toHaveBeenCalledWith("192.168.1.50:5555", ["C:\\a.txt"]);
  });

  it("shows saved offline notification history for a known device when persistence is enabled", async () => {
    const nowSec = Math.floor(Date.now() / 1000);
    useAppStore.setState({
      devices: [],
      savedDevices: [
        {
          id: "HW_OFFLINE_1",
          hw_serial: "HW_OFFLINE_1",
          label: "Pixel Saved",
          host: "192.168.1.99",
          port: 5555,
          lastSerial: "192.168.1.99:5555",
        },
      ],
      notificationStorage: {
        ...DEFAULT_NOTIFICATION_STORAGE,
        historyEnabled: true,
        largeIncomeThresholdByCurrency: {},
        perApp: {},
      },
    });
    mockPhoneGetNotificationHistory.mockResolvedValueOnce([
      {
        dedupeId: `HW_OFFLINE_1::k1::${nowSec - 30}`,
        hwSerial: "HW_OFFLINE_1",
        key: "k1",
        package: "com.example.chat",
        appLabel: "Example Chat",
        title: "Saved offline message",
        text: "Still encrypted locally",
        postedUnix: nowSec - 30,
        capturedUnix: nowSec - 25,
        hiddenLocal: false,
      },
    ]);

    await act(async () => {
      root.render(
        <PhoneView
          subTab="notifications"
          onSubTabChange={() => {}}
          selectedSerial={null}
          onSelectSerial={() => {}}
          notifications={[]}
          onRefreshNotifications={() => {}}
        />,
      );
    });

    expect(mockRepublish).not.toHaveBeenCalled();
    expect(container.textContent).toContain("Offline — showing saved history");
    expect(container.textContent).toContain("Still encrypted locally");
  });

  describe("a phone on adb without a connected Companion", () => {
    const line = "This phone's data comes through the Companion";

    it("shows one line on Overview instead of empty cards, and asks the phone nothing", async () => {
      await renderPhone("overview");
      expect(container.textContent).toContain(line);
      expect(container.textContent).toContain("pair it with this PC");
      expect(container.textContent).toContain("Quick actions");
      expect(container.textContent).not.toContain("Waiting for phone data");
      expect(container.textContent).not.toContain("Sent by the Companion");
      expect(mockRepublish).not.toHaveBeenCalled();
      expect(mockPhoneGetOverview).not.toHaveBeenCalled();
    });

    it.each(["messages", "notifications", "gallery", "apps"] as const)(
      "shows the shared empty state on %s, with a way to Overview",
      async (tab) => {
        const onSubTabChange = vi.fn();
        await renderPhone(tab, onSubTabChange);
        expect(container.textContent).toContain("Companion not connected");
        expect(container.textContent).toContain(line);
        const go = Array.from(container.querySelectorAll("button")).find(
          (b) => b.textContent === "Go to Overview",
        );
        await act(async () => go!.click());
        expect(onSubTabChange).toHaveBeenCalledWith("overview");
        expect(mockRepublish).not.toHaveBeenCalled();
        expect(mockPhoneGetOverview).not.toHaveBeenCalled();
      },
    );

    it("keeps the history saved on this PC readable", async () => {
      useAppStore.setState({
        savedDevices: [
          {
            id: "HW1",
            hw_serial: "HW1",
            label: "Saved",
            host: "192.168.1.50",
            port: 5555,
            lastSerial: "192.168.1.50:5555",
          },
        ],
        notificationStorage: {
          ...DEFAULT_NOTIFICATION_STORAGE,
          historyEnabled: true,
          largeIncomeThresholdByCurrency: {},
          perApp: {},
        },
      });
      mockPhoneGetSavedNotificationDevices.mockResolvedValue(["HW1"]);
      const nowSec = Math.floor(Date.now() / 1000);
      mockPhoneGetNotificationHistory.mockResolvedValue([
        {
          dedupeId: `HW1::k1::${nowSec - 30}`,
          hwSerial: "HW1",
          key: "k1",
          package: "com.example.chat",
          appLabel: "Example Chat",
          title: "Saved earlier",
          text: "Kept on this PC",
          postedUnix: nowSec - 30,
          capturedUnix: nowSec - 25,
          hiddenLocal: false,
        },
      ]);
      await renderPhone("notifications");
      await act(async () => void (await Promise.resolve()));
      expect(container.textContent).toContain("Showing saved history");
      expect(container.textContent).toContain(line);
      expect(container.textContent).not.toContain("Offline — showing saved history");
      expect(container.textContent).toContain("Kept on this PC");
    });

    it("still shows Money", async () => {
      await renderPhone("money");
      expect(container.textContent).toContain("Set up Money tracking");
      expect(container.textContent).not.toContain("Companion not connected");
    });

    it("keeps the Apps view when the link drops while it is open", async () => {
      linkCompanion();
      await renderPhone("apps");
      await act(async () => {
        useAppStore.setState({
          devices: useAppStore.getState().devices.map((d) => ({
            ...d,
            companion: { ...d.companion!, connected: false },
          })),
        });
      });
      expect(container.textContent).not.toContain("Companion not connected");
    });

    it("opens Overview for a saved Files tab", async () => {
      await renderPhone("files" as PhoneSubTab);
      expect(container.textContent).toContain("Quick actions");
    });
  });

  describe("the phone's Money with saving off on this PC", () => {
    const phoneRows = {
      ...EMPTY_MONEY,
      currencies: ["IDR"],
      transactions: [
        {
          id: "t1",
          hwSerial: "HW9",
          package: "com.example.bank",
          sourceId: "bank_1",
          appLabel: "Example Bank",
          sourceType: "bank",
          direction: "out",
          amountMinor: 100,
          scale: 2,
          currency: "IDR",
          category: "",
          classification: "normal",
          timestampMs: Date.now(),
        },
      ],
    };
    const status = (over: object) => ({
      state: "synced",
      phoneName: "Stand-in",
      lastBatchMs: Date.now(),
      phoneHasSources: true,
      sourceApps: 2,
      pending: 0,
      ...over,
    });
    const settle = () =>
      act(async () => {
        for (let i = 0; i < 5; i++) await Promise.resolve();
      });
    const companionPhone = (hwSerial: string | null) =>
      useAppStore.setState({
        devices: [
          {
            serial: "companion-abc",
            state: "companion",
            model: "Stand-in",
            product: "",
            hw_serial: hwSerial,
            companion: {
              deviceId: "abc",
              name: "Stand-in",
              connected: true,
              rttMs: null,
              debug: null,
              foreignAdb: false,
              linkQuestion: null,
            },
          },
        ],
      });

    it.each([
      ["never seen over adb", null, "companion-abc"],
      ["with adb off", "HW9", "HW9"],
    ])("shows the rows of a phone %s and counts its sources", async (_, hwSerial, asked) => {
      companionPhone(hwSerial);
      mockPhoneGetTransactions.mockResolvedValue(phoneRows);
      mockPhoneLinkMoneyStatus.mockResolvedValue(status({}));
      await renderPhone("money");
      await settle();
      expect(mockPhoneGetTransactions).toHaveBeenCalledWith({ hwSerial: asked });
      expect(mockPhoneLinkMoneyStatus).toHaveBeenCalledWith(asked);
      expect(container.textContent).toContain("Example Bank");
      expect(container.textContent).not.toContain("Set up Money tracking");
      expect(container.textContent).toContain("wallet notifications · 2 apps");
    });

    it("leaves the count out while it is unknown", async () => {
      companionPhone(null);
      mockPhoneLinkMoneyStatus.mockResolvedValue(status({ state: "waiting", sourceApps: null }));
      await renderPhone("money");
      await settle();
      expect(container.textContent).toContain("wallet notifications");
      expect(container.textContent).not.toContain("0 apps");
    });

    it("opens a phone with synced Money while it is offline", async () => {
      useAppStore.setState({
        devices: [],
        savedDevices: [
          {
            id: "HW_ADB_ONLY",
            hw_serial: "HW_ADB_ONLY",
            label: "Only adb",
            host: "192.168.1.99",
            port: 5555,
            lastSerial: "192.168.1.99:5555",
          },
        ],
      });
      mockPhoneGetSavedNotificationDevices.mockResolvedValue(["HW9"]);
      mockPhoneGetTransactions.mockResolvedValue(phoneRows);
      await renderPhone("money");
      await settle();
      expect(container.textContent).toContain("Example Bank");
      const options = [...container.querySelectorAll<HTMLOptionElement>("#phone-device-select option")].map((o) => o.value);
      expect(options).toEqual(["HW9"]);
    });

    it("offers saved Money, not saved notifications, on other offline tabs", async () => {
      useAppStore.setState({ devices: [] });
      mockPhoneGetSavedNotificationDevices.mockResolvedValue(["HW9"]);
      const change = vi.fn();
      await renderPhone("overview", change);
      await settle();
      expect(container.textContent).not.toContain("View saved notifications");
      const go = [...container.querySelectorAll("button")].find(
        (b) => b.textContent === "View saved Money",
      );
      await act(async () => go!.click());
      expect(change).toHaveBeenCalledWith("money");
    });
  });

  describe("what the phone does not send (SPEC-35)", () => {
    const withRules = (rules: object | null, connected = true) =>
      useAppStore.setState({
        devices: [
          {
            serial: "companion-abc",
            state: "companion",
            model: "Stand-in",
            product: "",
            hw_serial: null,
            companion: {
              deviceId: "abc",
              name: "Stand-in",
              connected,
              rttMs: null,
              debug: null,
              foreignAdb: false,
              linkQuestion: null,
              rules: rules as never,
            },
          },
        ],
      });
    const OFF = { notifications: false, money: false, photos: false, history_days: null };
    const ON = { notifications: true, money: true, photos: true, history_days: null };
    const note = (what: string) =>
      `Stand-in does not send ${what} to this PC. Turn it on in the Companion: PCs, then this PC.`;

    it.each([
      ["money", "Money"],
      ["notifications", "notifications"],
      ["messages", "messages"],
      ["gallery", "photos"],
    ] as const)("says so on %s", async (tab, what) => {
      withRules(OFF);
      await renderPhone(tab);
      expect(container.textContent).toContain(note(what));
      // Not beside a second, different instruction.
      expect(container.textContent).not.toContain("Photos are off on this phone");
    });

    it.each([
      ["turned on", ON],
      ["not said", null],
    ])("says nothing when it is %s", async (_, rules) => {
      withRules(rules);
      for (const tab of ["money", "notifications", "messages", "gallery"] as const) {
        await renderPhone(tab);
        expect(container.textContent).not.toContain("does not send");
      }
    });
  });

  describe("history saved for a phone with saving off here (SPEC-35)", () => {
    const settle = () =>
      act(async () => {
        for (let i = 0; i < 5; i++) await Promise.resolve();
      });

    it("is offered and shown while the phone is offline", async () => {
      useAppStore.setState({ devices: [] });
      mockPhoneGetSavedNotificationDevices.mockResolvedValue(["HW9"]);
      mockPhoneGetSavedHistoryDevices.mockResolvedValue(["HW9"]);
      const change = vi.fn();
      await renderPhone("overview", change);
      await settle();
      const go = [...container.querySelectorAll("button")].find(
        (b) => b.textContent === "View saved notifications",
      );
      await act(async () => go!.click());
      expect(change).toHaveBeenCalledWith("notifications");
      await renderPhone("notifications");
      await settle();
      expect(container.textContent).toContain("Offline — showing saved history");
      expect(mockPhoneGetNotificationHistory).toHaveBeenCalledWith("HW9", 200);
    });

    it("is shown for a phone on adb without its Companion", async () => {
      mockPhoneGetSavedNotificationDevices.mockResolvedValue(["192.168.1.50:5555"]);
      mockPhoneGetSavedHistoryDevices.mockResolvedValue(["192.168.1.50:5555"]);
      await renderPhone("notifications");
      await settle();
      expect(container.textContent).not.toContain("Companion not connected");
    });
  });

  it("renders Money tab below Notifications and wires Settings navigation from setup state", async () => {
    const onOpenSettings = vi.fn();
    await act(async () => {
      root.render(
        <PhoneView
          subTab="money"
          onSubTabChange={() => {}}
          selectedSerial="192.168.1.50:5555"
          onSelectSerial={() => {}}
          notifications={[]}
          onRefreshNotifications={() => {}}
          onOpenSettings={onOpenSettings}
        />,
      );
    });

    const navButtons = Array.from(container.querySelectorAll('nav[aria-label="Phone sections"] button'));
    const labels = navButtons.map((b) => b.textContent?.trim());
    expect(labels.indexOf("Money")).toBe(labels.indexOf("Notifications") + 1);

    const openSettingsBtn = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Open Settings"),
    );
    expect(openSettingsBtn).toBeTruthy();
    await act(async () => {
      openSettingsBtn!.click();
    });
    expect(onOpenSettings).toHaveBeenCalledTimes(1);
  });
});
