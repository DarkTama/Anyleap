import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "@/store/useAppStore";
import { usePhoneHubStore } from "@/stores/phoneHubStore";
import type { Conversation, PhoneHubNotification } from "@/types/phone";

const mockPhoneOpenApp = vi.fn((..._args: unknown[]) => Promise.resolve({}));
const mockPhoneGetConversations = vi.fn<(...args: unknown[]) => Promise<Conversation[]>>(() =>
  Promise.resolve([]),
);
const mockPhoneMarkConversationRead = vi.fn((..._args: unknown[]) => Promise.resolve());
const mockPhoneGetNotificationHistory = vi.fn<(...args: unknown[]) => Promise<unknown[]>>(() =>
  Promise.resolve([]),
);
const mockPhoneSetNotificationHidden = vi.fn((..._args: unknown[]) => Promise.resolve());
const mockPhoneDeleteAllNotificationData = vi.fn((..._args: unknown[]) => Promise.resolve({}));

const mockPhoneLinkDismiss = vi.fn((..._args: unknown[]) => Promise.resolve());
const mockPhoneLinkReply = vi.fn((..._args: unknown[]) => Promise.resolve());

vi.mock("@/lib/tauri", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/tauri")>()),
  phoneLinkDismiss: (...args: unknown[]) => mockPhoneLinkDismiss(...args),
  phoneLinkReply: (...args: unknown[]) => mockPhoneLinkReply(...args),
}));

vi.mock("@/services/phoneHubService", () => ({
  phoneOpenApp: (...args: unknown[]) => mockPhoneOpenApp(...args),
  phoneGetConversations: (...args: unknown[]) => mockPhoneGetConversations(...args),
  phoneMarkConversationRead: (...args: unknown[]) =>
    mockPhoneMarkConversationRead(...args),
  phoneGetNotificationHistory: (...args: unknown[]) =>
    mockPhoneGetNotificationHistory(...args),
  phoneSetNotificationHidden: (...args: unknown[]) =>
    mockPhoneSetNotificationHidden(...args),
  phoneDeleteAllNotificationData: (...args: unknown[]) =>
    mockPhoneDeleteAllNotificationData(...args),
}));

vi.mock("@/lib/persist", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/persist")>();
  return {
    ...actual,
    saveAppPrefs: vi.fn(() => Promise.resolve()),
    saveNotificationStorage: vi.fn(() => Promise.resolve()),
  };
});

import { DEFAULT_NOTIFICATION_STORAGE } from "@/lib/notificationStorage";
import { NotificationsView } from "../NotificationsView";
import { MessagesView } from "../MessagesView";

describe("NotificationsView & MessagesView (SPEC-27b + SPEC-33 Phase 1)", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    mockPhoneOpenApp.mockClear();
    mockPhoneGetConversations.mockClear();
    mockPhoneMarkConversationRead.mockClear();
    mockPhoneGetNotificationHistory.mockReset();
    mockPhoneGetNotificationHistory.mockResolvedValue([]);
    mockPhoneSetNotificationHidden.mockClear();
    mockPhoneDeleteAllNotificationData.mockClear();
    mockPhoneLinkDismiss.mockClear();
    mockPhoneLinkReply.mockReset();
    mockPhoneLinkReply.mockResolvedValue(undefined);
    usePhoneHubStore.getState().reset();
    useAppStore.getState().setNotificationStorage({
      ...DEFAULT_NOTIFICATION_STORAGE,
      largeIncomeThresholdByCurrency: {},
      perApp: {},
    });
    useAppStore.getState().setVaultError(null);
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
  });

  it("does not offer to open an app when the phone has no adb", async () => {
    await act(async () => {
      root.render(
        <NotificationsView
          serial="companion-abc"
          noAdb
          notifications={[
            {
              key: "k1",
              package: "app.example.chat",
              appLabel: "Chat",
              title: "Alex",
              text: "Sample body",
              postedUnix: Math.floor(Date.now() / 1000),
            },
          ]}
          onRefresh={() => {}}
        />,
      );
    });
    const menu = container.querySelector<HTMLButtonElement>('[aria-haspopup="menu"]')!;
    await act(async () => menu.click());
    expect(container.textContent).toContain("Mute Chat");
    expect(container.textContent).not.toContain("on PC");
  });

  const companionItem = (key: string, dismissable: boolean): PhoneHubNotification => ({
    key,
    package: "app.example.chat",
    appLabel: "Chat",
    title: `Title ${key}`,
    text: "Sample body",
    postedUnix: Math.floor(Date.now() / 1000),
    dismissable,
  });

  async function renderNotifications(items: PhoneHubNotification[]) {
    await act(async () => {
      root.render(
        <NotificationsView
          serial="companion-abc"
          noAdb
          notifications={items}
          onRefresh={() => {}}
        />,
      );
    });
  }

  const dismissButtons = () =>
    container.querySelectorAll<HTMLButtonElement>('button[aria-label="Dismiss on phone"]');

  it("offers Dismiss on phone only for dismissable notifications", async () => {
    await renderNotifications([companionItem("a", true), companionItem("b", false)]);
    expect(dismissButtons()).toHaveLength(1);
    expect(container.textContent).toContain("Companion · live");
    await act(async () => dismissButtons()[0].click());
    expect(mockPhoneLinkDismiss).toHaveBeenCalledWith("companion-abc", "a");
    expect(container.textContent).not.toContain("Title a");
    expect(container.textContent).toContain("Title b");
  });

  it("keeps the notification and says why when the dismiss fails", async () => {
    mockPhoneLinkDismiss.mockRejectedValueOnce("The phone did not answer");
    await renderNotifications([companionItem("a", true)]);
    await act(async () => dismissButtons()[0].click());
    expect(container.querySelector('[role="alert"]')?.textContent).toBe(
      "The phone did not answer",
    );
    expect(container.textContent).toContain("Title a");
  });

  async function openChat(
    canReply: boolean,
    companion = true,
    serial = "companion-abc",
    phoneId = "abc",
    lines: Conversation["messages"] = [{ sender: "Alex", text: "Sample line", timestampMs: 1000 }],
  ) {
    const conversation: Conversation = {
      package: "app.example.chat",
      appLabel: "Chat",
      key: "app.example.chat::Alex",
      title: "Alex",
      isGroup: false,
      messages: lines,
      unread: 0,
      canReply,
    };
    mockPhoneGetConversations.mockResolvedValue([conversation]);
    await act(async () => {
      root.render(<MessagesView serial={serial} phoneId={phoneId} companion={companion} />);
    });
    const row = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Alex"),
    )!;
    await act(async () => row.click());
  }

  async function typeAndEnter(text: string) {
    const box = container.querySelector("textarea")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(
        box,
        text,
      );
      box.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      box.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
  }

  it("shows the composer only for a chat the phone can answer, and sends on Enter", async () => {
    await openChat(true);
    await typeAndEnter("On my way");
    expect(mockPhoneLinkReply).toHaveBeenCalledWith(
      "companion-abc",
      "app.example.chat::Alex",
      "On my way",
    );
    expect(container.querySelector("textarea")!.value).toBe("");
    expect(container.textContent).toContain(
      "Kept in memory until AnyLeap closes or the phone is unpaired.",
    );
  });

  it("says a reply was passed to the app until the app shows it", async () => {
    const mine = { sender: "You", fromMe: true };
    await openChat(true, true, "companion-abc", "abc", [
      { ...mine, text: "Seen by the app", timestampMs: 1000 },
      { ...mine, text: "On its way", timestampMs: 2000, localEcho: true },
    ]);
    const thread = container.querySelector('[role="log"]')!;
    expect(thread.textContent!.match(/Passed to Chat/g)).toHaveLength(1);
    expect(thread.textContent).toContain("On its way");
    // The next reply is not held back.
    await typeAndEnter("And another");
    expect(mockPhoneLinkReply).toHaveBeenCalledTimes(1);
  });

  it("keeps the draft and shows the error when a reply is rejected", async () => {
    mockPhoneLinkReply.mockRejectedValue("The phone did not answer");
    await openChat(true);
    await typeAndEnter("On my way");
    expect(container.querySelector('[role="alert"]')?.textContent).toBe(
      "The phone did not answer",
    );
    expect(container.querySelector("textarea")!.value).toBe("On my way");
  });

  async function stopBeingAnswerable() {
    const list = usePhoneHubStore.getState().conversationsBySerial["companion-abc"];
    await act(async () => {
      usePhoneHubStore.getState().applyConversations(
        "companion-abc",
        list.map((c) => ({ ...c, canReply: false })),
      );
    });
  }

  const copyDraftButton = () =>
    Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Copy draft"),
    );

  async function type(text: string) {
    const box = container.querySelector("textarea")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(
        box,
        text,
      );
      box.dispatchEvent(new Event("input", { bubbles: true }));
    });
  }

  it("keeps a half-typed reply when the chat stops being answerable", async () => {
    const writeText = vi.fn(() => Promise.resolve());
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    await openChat(true);
    await type("Half a thought");
    await stopBeingAnswerable();
    expect(container.textContent).toContain(
      "This chat cannot be answered from the PC right now.",
    );
    await act(async () => copyDraftButton()!.click());
    expect(writeText).toHaveBeenCalledWith("Half a thought");
    expect(container.textContent).toContain("Draft copied");
    // Answerable again: the text is back in the box.
    const list = usePhoneHubStore.getState().conversationsBySerial["companion-abc"];
    await act(async () => {
      usePhoneHubStore.getState().applyConversations(
        "companion-abc",
        list.map((c) => ({ ...c, canReply: true })),
      );
    });
    expect(container.querySelector("textarea")!.value).toBe("Half a thought");
  });

  it("keeps the draft when a reply fails because the chat is no longer answerable", async () => {
    await openChat(true);
    mockPhoneLinkReply.mockImplementation(async () => {
      await stopBeingAnswerable();
      throw "This conversation cannot be answered from the PC right now";
    });
    await typeAndEnter("On my way");
    expect(container.querySelector('[role="alert"]')?.textContent).toBe(
      "This conversation cannot be answered from the PC right now",
    );
    expect(copyDraftButton()).toBeDefined();
  });

  it("keeps the draft across a lost view and a changed serial, for that phone only", async () => {
    await openChat(true);
    await type("Half a thought");
    // The link drops (the view goes away), then adb gives the same phone another serial.
    await act(async () => root.render(<div />));
    await openChat(true, true, "USB1");
    expect(container.querySelector("textarea")!.value).toBe("Half a thought");

    await act(async () => root.render(<div />));
    await openChat(true, true, "companion-other", "other");
    expect(container.querySelector("textarea")!.value).toBe("");
  });

  it("keeps both texts when a send fails after more was typed", async () => {
    let fail!: (reason: string) => void;
    mockPhoneLinkReply.mockImplementation(() => new Promise<void>((_, reject) => (fail = reject)));
    await openChat(true);
    await typeAndEnter("First");
    await type("Second");
    await act(async () => fail("The phone did not answer"));
    expect(container.querySelector("textarea")!.value).toBe("First\nSecond");
  });

  it("says why when the chat cannot be answered, and leaves adb-only copy alone", async () => {
    await openChat(false);
    expect(container.querySelector("textarea")).toBeNull();
    expect(container.textContent).toContain(
      "This chat cannot be answered from the PC right now.",
    );
    await openChat(false, false);
    expect(container.textContent).toContain("Read-only — replies need the phone.");
  });

  it("shows the user's own lines as You, whatever name the phone gave them", async () => {
    mockPhoneGetConversations.mockResolvedValue([
      {
        package: "app.example.chat",
        appLabel: "Chat",
        key: "app.example.chat::Alex",
        title: "Alex",
        isGroup: true,
        messages: [{ sender: "Robin", text: "Mine from the phone", timestampMs: 1000, fromMe: true }],
        unread: 0,
      },
    ]);
    await act(async () => {
      root.render(<MessagesView serial="companion-abc" companion />);
    });
    expect(container.textContent).toContain("You: Mine from the phone");
    const row = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Alex"),
    )!;
    await act(async () => row.click());
    const log = container.querySelector('[role="log"]')!;
    expect(log.textContent).toContain("You");
    expect(log.textContent).not.toContain("Robin");
    expect(log.querySelector(".self-end")).not.toBeNull();
  });

  it("excludes muted apps from NotificationsView list and allows muting/unmuting", async () => {
    usePhoneHubStore.getState().setMutedPackages(["app.example.games"]);

    const items: PhoneHubNotification[] = [
      {
        key: "k1",
        package: "app.example.chat",
        appLabel: "Chat",
        title: "Alex",
        text: "Are we still on?",
        postedUnix: 200,
      },
      {
        key: "k2",
        package: "app.example.games",
        appLabel: "Games",
        title: "Energy full",
        text: "Come back!",
        postedUnix: 300,
      },
    ];

    await act(async () => {
      root.render(
        <NotificationsView
          serial="serial-1"
          notifications={items}
          onRefresh={() => {}}
        />,
      );
    });

    expect(container.textContent).toContain("Are we still on?");
    expect(container.textContent).not.toContain("Energy full");
    expect(container.textContent).toContain("1 notification from muted apps is hidden.");

    // Open Mute… menu for Chat and verify "Open Chat on PC" + "Mute Chat"
    const muteTrigger = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Mute… Chat"]',
    );
    await act(async () => {
      muteTrigger?.click();
    });

    const openMenuItem = Array.from(
      container.querySelectorAll<HTMLButtonElement>('[role="menuitem"]'),
    ).find((b) => b.textContent?.includes("Open Chat on PC"));
    expect(openMenuItem).toBeDefined();

    await act(async () => {
      openMenuItem?.click();
    });
    expect(mockPhoneOpenApp).toHaveBeenCalledWith("serial-1", "app.example.chat");
  });

  it("moves items to Yesterday as soon as midnight passes", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date(2026, 5, 15, 23, 59, 50));
    const items: PhoneHubNotification[] = [
      {
        key: "k-late",
        package: "com.example.chat",
        appLabel: "Example Chat",
        title: "Late one",
        text: "Still up?",
        postedUnix: Math.floor(Date.now() / 1000) - 60,
      },
    ];
    await act(async () => {
      root.render(
        <NotificationsView
          serial="serial-1"
          notifications={items}
          onRefresh={() => {}}
        />,
      );
    });
    expect(container.textContent).toContain("Today");

    // Eleven seconds later: past midnight, well before the 30 s refresh.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(11_000);
    });
    expect(container.textContent).toContain("Yesterday");
    expect(container.textContent).not.toContain("Today");
  });

  it("renders date sections, stacks same-title items, clamps with Show more, and collapses app groups", async () => {
    // Midday: the items 2 and 5 minutes old are both "today", whenever the suite runs.
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date(2026, 5, 15, 12, 0));
    const nowSec = Math.floor(Date.now() / 1000);
    const yesterdaySec = nowSec - 24 * 3600;
    const earlierSec = nowSec - 5 * 24 * 3600;

    const items: PhoneHubNotification[] = [
      {
        key: "k-today-1",
        package: "com.example.chat",
        appLabel: "Example Chat",
        title: "Project Thread",
        text: "First\n\n\nSecond   line\nThird line extra",
        postedUnix: nowSec - 120,
      },
      {
        key: "k-today-2",
        package: "com.example.chat",
        appLabel: "Example Chat",
        title: "project thread",
        text: "Older message in same stack",
        postedUnix: nowSec - 300,
      },
      {
        key: "k-yest",
        package: "com.example.mail",
        appLabel: "Example Mail",
        title: "Weekly digest",
        text: "Summary ready",
        postedUnix: yesterdaySec,
      },
      {
        key: "k-early",
        package: "com.example.notes",
        appLabel: "Example Notes",
        title: "Reminder",
        text: "Buy milk",
        postedUnix: earlierSec,
      },
    ];

    await act(async () => {
      root.render(
        <NotificationsView
          serial="serial-1"
          notifications={items}
          onRefresh={() => {}}
        />,
      );
    });

    expect(container.textContent).toContain("Today");
    expect(container.textContent).toContain("Yesterday");
    expect(container.textContent).toContain("Earlier");

    // Collapsed whitespace preview on top of stack; older item tucked under +1 more
    expect(container.textContent).toContain("First\nSecond line\nThird line extra");
    expect(container.textContent).not.toContain("Older message in same stack");

    const showMoreBtn = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Show more"),
    );
    expect(showMoreBtn?.getAttribute("aria-expanded")).toBe("false");
    await act(async () => {
      showMoreBtn?.click();
    });
    expect(showMoreBtn?.getAttribute("aria-expanded")).toBe("true");
    expect(showMoreBtn?.textContent).toContain("Show less");

    const stackBtn = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("+1 more"),
    );
    expect(stackBtn?.getAttribute("aria-expanded")).toBe("false");
    await act(async () => {
      stackBtn?.click();
    });
    expect(container.textContent).toContain("Older message in same stack");

    // Collapse Example Chat group
    const collapseBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Collapse Example Chat notifications"]',
    );
    expect(collapseBtn?.getAttribute("aria-expanded")).toBe("true");
    await act(async () => {
      collapseBtn?.click();
    });
    expect(container.textContent).not.toContain("Older message in same stack");
  });

  it("filters by app chip and search query with Escape to clear", async () => {
    const nowSec = Math.floor(Date.now() / 1000);
    const items: PhoneHubNotification[] = [
      {
        key: "k1",
        package: "com.example.chat",
        appLabel: "Example Chat",
        title: "Sam",
        text: "Meet at 5pm",
        postedUnix: nowSec - 60,
      },
      {
        key: "k2",
        package: "com.example.shop",
        appLabel: "Example Shop",
        title: "Order shipped",
        text: "Parcel #42 on the way",
        postedUnix: nowSec - 120,
      },
    ];

    await act(async () => {
      root.render(
        <NotificationsView
          serial="serial-1"
          notifications={items}
          onRefresh={() => {}}
        />,
      );
    });

    const shopChip = Array.from(
      container.querySelectorAll<HTMLButtonElement>('[aria-label="Filter notifications by app"] button'),
    ).find((b) => b.textContent?.includes("Example Shop"));
    await act(async () => {
      shopChip?.click();
    });
    expect(container.textContent).toContain("Parcel #42 on the way");
    expect(container.textContent).not.toContain("Meet at 5pm");

    const allChip = Array.from(
      container.querySelectorAll<HTMLButtonElement>('[aria-label="Filter notifications by app"] button'),
    ).find((b) => b.textContent?.startsWith("All"));
    await act(async () => {
      allChip?.click();
    });

    const searchInput = container.querySelector<HTMLInputElement>('input[type="search"]');
    expect(searchInput).not.toBeNull();
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      setter?.call(searchInput, "5pm");
      searchInput?.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(container.textContent).toContain("Meet at 5pm");
    expect(container.textContent).not.toContain("Parcel #42 on the way");

    await act(async () => {
      searchInput?.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
      );
    });
    expect(container.textContent).toContain("Parcel #42 on the way");
  });

  it("shows, masks and hides what is saved for the phone with saving off here", async () => {
    const saved = {
      key: "s1",
      dedupeId: "HW1::s1::1",
      package: "com.example.bank",
      appLabel: "Example Bank",
      title: "Saved for the phone",
      text: "Made-up text",
      postedUnix: Math.floor(Date.now() / 1000) - 60,
      hwSerial: "HW1",
      hiddenLocal: false,
      byPhone: true,
    };
    mockPhoneGetNotificationHistory.mockResolvedValue([saved]);
    useAppStore.getState().setNotificationStorage({
      ...DEFAULT_NOTIFICATION_STORAGE,
      historyEnabled: false,
      largeIncomeThresholdByCurrency: {},
      perApp: {},
    });
    usePhoneHubStore.getState().setSensitivePackages(["com.example.bank"]);
    await renderNotifications([]);
    await act(async () => {});
    expect(container.textContent).toContain("Sensitive content hidden");
    expect(container.textContent).not.toContain("Saved for the phone");
    const hide = container.querySelector<HTMLButtonElement>('button[aria-label^="Hide"]');
    await act(async () => hide!.click());
    expect(mockPhoneSetNotificationHidden).toHaveBeenCalledWith("HW1::s1::1", true);
  });

  it("masks sensitive apps, hides toast preview, re-masks on unmount, and supports local Hide", async () => {
    const nowSec = Math.floor(Date.now() / 1000);
    useAppStore.setState((s) => ({
      appPrefs: { ...s.appPrefs, desktopNotifications: true },
    }));
    usePhoneHubStore.getState().setSensitivePackages(["com.example.bank"]);

    const items: PhoneHubNotification[] = [
      {
        key: "k1",
        package: "com.example.bank",
        appLabel: "Example Bank",
        title: "OTP Code 987654",
        text: "Use 987654 to approve transfer",
        postedUnix: nowSec - 30,
      },
    ];

    await act(async () => {
      root.render(
        <NotificationsView
          serial="serial-1"
          notifications={items}
          onRefresh={() => {}}
        />,
      );
    });

    expect(container.textContent).toContain("Sensitive content hidden — click to reveal");
    expect(container.textContent).not.toContain("987654");
    expect(container.textContent).toContain("New notification from Example Bank");

    const revealBtn = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Sensitive content hidden"),
    );
    await act(async () => {
      revealBtn?.click();
    });
    expect(container.textContent).toContain("OTP Code 987654");

    // Switching tabs/unmounting re-masks automatically
    await act(async () => {
      root.unmount();
    });
    root = createRoot(container);
    await act(async () => {
      root.render(
        <NotificationsView
          serial="serial-1"
          notifications={items}
          onRefresh={() => {}}
        />,
      );
    });
    expect(container.textContent).toContain("Sensitive content hidden — click to reveal");
    expect(container.textContent).not.toContain("987654");

    // Local Hide removes item without dismissing on phone and allows restoring
    const hideBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Hide in AnyLeap"]',
    );
    await act(async () => {
      hideBtn?.click();
    });
    expect(container.textContent).not.toContain("Sensitive content hidden — click to reveal");
    const restoreBtn = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("1 hidden · Show"),
    );
    expect(restoreBtn).toBeDefined();
    await act(async () => {
      restoreBtn?.click();
    });
    expect(container.textContent).toContain("Sensitive content hidden — click to reveal");
  });

  it("renders deterministic colored letter avatars in headers, chips, and toast preview", async () => {
    const nowSec = Math.floor(Date.now() / 1000);
    const items: PhoneHubNotification[] = [
      {
        key: "k1",
        package: "com.example.onepass",
        appLabel: "1Password",
        title: "Alert",
        text: "Ready",
        postedUnix: nowSec - 10,
      },
      {
        key: "k2",
        package: "com.example.chat",
        appLabel: "Chat",
        title: "Ping",
        text: "Yo",
        postedUnix: nowSec - 20,
      },
    ];

    await act(async () => {
      root.render(
        <NotificationsView
          serial="serial-1"
          notifications={items}
          onRefresh={() => {}}
        />,
      );
    });

    expect(container.querySelectorAll("img").length).toBe(0);
    // "1Password" falls back to package last segment "onepass" -> "O"
    const avatars = Array.from(container.querySelectorAll('span[aria-hidden="true"]'));
    expect(avatars.some((el) => el.textContent === "O" && (el as HTMLElement).style.backgroundColor)).toBe(
      true,
    );
    expect(avatars.some((el) => el.textContent === "C" && (el as HTMLElement).style.backgroundColor)).toBe(
      true,
    );
  });

  it("renders MessagesView empty state explaining memory-only capture limitation", async () => {
    mockPhoneGetConversations.mockResolvedValueOnce([]);
    await act(async () => {
      root.render(<MessagesView serial="serial-1" />);
    });

    expect(container.textContent).toContain("No messages yet");
    expect(container.textContent).toContain(
      "only messages that arrive as notifications are captured",
    );
  });

  it("orders conversations newest-first and marks read on click", async () => {
    const convs: Conversation[] = [
      {
        package: "app.example.chat",
        appLabel: "Chat",
        key: "old",
        title: "Sam",
        isGroup: false,
        messages: [{ sender: "Sam", text: "Earlier", timestampMs: 1000 }],
        unread: 0,
      },
      {
        package: "app.example.chat",
        appLabel: "Chat",
        key: "new",
        title: "Alex",
        isGroup: false,
        messages: [{ sender: "Alex", text: "Latest", timestampMs: 2000 }],
        unread: 2,
      },
    ];
    mockPhoneGetConversations.mockResolvedValueOnce(convs);

    await act(async () => {
      root.render(<MessagesView serial="serial-1" />);
    });

    const buttons = Array.from(
      container.querySelectorAll<HTMLButtonElement>("aside button"),
    );
    expect(buttons[0]?.textContent).toContain("Alex");
    expect(buttons[1]?.textContent).toContain("Sam");

    await act(async () => {
      buttons[0]?.click();
    });

    expect(mockPhoneMarkConversationRead).toHaveBeenCalledWith("serial-1", "new");
    expect(container.textContent).toContain("Read-only — replies need the phone.");
    expect(container.textContent).toContain("2 new messages");
  });

  it("hydrates saved notification history, shows retention & source badges, and displays offline banner", async () => {
    const nowSec = Math.floor(Date.now() / 1000);
    useAppStore.getState().setNotificationStorage({
      version: 2,
      historyEnabled: true,
      transactionRetention: "1y",
      transferMatchWindowMinutes: 15,
      largeIncomeThresholdByCurrency: {},
      perApp: {
        "com.example.bank": {
          retention: "history",
          retentionDays: 30,
          sensitive: false,
          moneySources: [
            {
              id: "src_1",
              type: "bank",
              ruleTemplate: "generic_bank",
              enabled: true,
            },
          ],
        },
      },
    });
    mockPhoneGetNotificationHistory.mockResolvedValueOnce([
      {
        dedupeId: `HW1::k1::${nowSec - 60}`,
        hwSerial: "HW1",
        key: "k1",
        package: "com.example.bank",
        appLabel: "Example Bank",
        title: "Saved Alert",
        text: "Historical encrypted item",
        postedUnix: nowSec - 60,
        capturedUnix: nowSec - 55,
        hiddenLocal: false,
      },
    ]);

    await act(async () => {
      root.render(
        <NotificationsView
          serial="HW1"
          hwSerial="HW1"
          isOffline={true}
          notifications={[]}
          onRefresh={() => {}}
        />,
      );
    });

    expect(mockPhoneGetNotificationHistory).toHaveBeenCalledWith("HW1", 200);
    expect(container.textContent).toContain("Offline — showing saved history");
    expect(container.textContent).toContain("Historical encrypted item");
    expect(container.textContent).toContain("History · 30d · Settings");
    expect(container.textContent).toContain("Bank");

    const hideBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Hide in AnyLeap"]',
    );
    await act(async () => {
      hideBtn?.click();
    });
    expect(mockPhoneSetNotificationHidden).toHaveBeenCalledWith(
      `HW1::k1::${nowSec - 60}`,
      true,
    );
  });
});
