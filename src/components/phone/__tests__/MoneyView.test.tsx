import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  DEFAULT_NOTIFICATION_STORAGE,
  type NotificationStorageSettings,
} from "@/lib/notificationStorage";
import { useAppStore } from "@/store/useAppStore";
import type {
  LiabilityEvent,
  MoneyVaultSnapshot,
  StoredTransaction,
} from "@/types/phone";

const mockPhoneGetTransactions = vi.fn<
  (...args: unknown[]) => Promise<MoneyVaultSnapshot>
>();
const mockPhoneApplyTransactionCorrection = vi.fn<
  (...args: unknown[]) => Promise<unknown>
>();
const mockPhoneResolveLiabilityEvent = vi.fn<
  (...args: unknown[]) => Promise<unknown>
>();
const mockPhoneLinkMoneyStatus = vi.fn<(...args: unknown[]) => Promise<unknown>>();
const mockPhoneLinkMoneyAdd = vi.fn<(...args: unknown[]) => Promise<unknown>>();
const mockPhoneLinkMoneyPut = vi.fn<(...args: unknown[]) => Promise<unknown>>();
const mockPhoneLinkMoneyRemove = vi.fn<(...args: unknown[]) => Promise<unknown>>();
const mockOnPhoneNotifications = vi.fn<
  (...args: unknown[]) => Promise<() => void>
>(() => Promise.resolve(() => {}));

vi.mock("@/services/phoneHubService", () => ({
  phoneGetTransactions: (...args: unknown[]) => mockPhoneGetTransactions(...args),
  phoneApplyTransactionCorrection: (...args: unknown[]) =>
    mockPhoneApplyTransactionCorrection(...args),
  phoneResolveLiabilityEvent: (...args: unknown[]) =>
    mockPhoneResolveLiabilityEvent(...args),
  onPhoneNotifications: (...args: unknown[]) => mockOnPhoneNotifications(...args),
  phoneLinkMoneyStatus: (...args: unknown[]) => mockPhoneLinkMoneyStatus(...args),
  onPhoneLinkMoney: () => Promise.resolve(() => {}),
  phoneLinkMoneyAdd: (...args: unknown[]) => mockPhoneLinkMoneyAdd(...args),
  phoneLinkMoneyPut: (...args: unknown[]) => mockPhoneLinkMoneyPut(...args),
  phoneLinkMoneyRemove: (...args: unknown[]) => mockPhoneLinkMoneyRemove(...args),
}));

import { MoneyView } from "../MoneyView";

function makeTx(overrides: Partial<StoredTransaction> = {}): StoredTransaction {
  return {
    id: "tx_default",
    dedupeId: "HW1::k::1",
    hwSerial: "HW1",
    package: "com.example.bank",
    sourceId: "src_bank_1",
    appLabel: "Example Bank",
    sourceType: "bank",
    subAccount: null,
    direction: "out",
    amountMinor: 120_000_00,
    scale: 2,
    currency: "IDR",
    category: "Groceries",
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
    timestampMs: Date.now() - 10_000,
    ruleId: "r1",
    ...overrides,
  };
}

function makeBillPaid(overrides: Partial<LiabilityEvent> = {}): LiabilityEvent {
  return {
    id: "ev_bill_1",
    dedupeId: "HW1::k_bill::2",
    hwSerial: "HW1",
    package: "com.example.shop",
    sourceId: "src_cc_1",
    appLabel: "Example Shop",
    sourceType: "credit_card",
    eventType: "bill_paid",
    subAccount: "sa_hash_1",
    status: "unmatched_needs_review",
    linkedTxId: null,
    resolvedAmountMinor: null,
    resolvedCurrency: null,
    scale: null,
    manualLocked: false,
    duplicateOf: null,
    timestampMs: Date.now() - 5_000,
    ruleId: "r_bill",
    ...overrides,
  };
}

function enabledStorage(
  thresholds: Record<string, number> = {},
): NotificationStorageSettings {
  return {
    ...DEFAULT_NOTIFICATION_STORAGE,
    historyEnabled: true,
    largeIncomeThresholdByCurrency: thresholds,
    perApp: {
      "com.example.bank": {
        retention: "transactions",
        retentionDays: 30,
        sensitive: true,
        moneySources: [
          {
            id: "src_bank_1",
            type: "bank",
            ruleTemplate: "generic_bank",
            enabled: true,
            label: "Primary Bank",
          },
        ],
      },
      "com.example.shop": {
        retention: "transactions",
        retentionDays: 30,
        sensitive: true,
        moneySources: [
          {
            id: "src_cc_1",
            type: "credit_card",
            ruleTemplate: "generic_credit_card",
            enabled: true,
            label: "Shop Card",
          },
        ],
      },
    },
  };
}

const EMPTY: MoneyVaultSnapshot = {
  transactions: [],
  liabilityEvents: [],
  subAccountNicknames: {},
  currencies: [],
  ruleWarnings: [],
};

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

describe("MoneyView (SPEC-33 Phase 3)", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    // Fixtures are seconds old and the view totals "this month": mid-month, so they are
    // in it whenever the suite runs. Only Date is faked; timers stay real.
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date(2026, 5, 15, 12, 0));
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    mockPhoneGetTransactions.mockReset();
    mockPhoneApplyTransactionCorrection.mockReset();
    mockPhoneResolveLiabilityEvent.mockReset();
    mockOnPhoneNotifications.mockClear();
    mockPhoneLinkMoneyStatus.mockReset();
    mockPhoneLinkMoneyStatus.mockResolvedValue({
      state: "none",
      phoneName: null,
      lastBatchMs: null,
      phoneHasSources: false,
    });

    useAppStore.getState().setVaultError(null);
    useAppStore.getState().setNotificationStorage({
      ...DEFAULT_NOTIFICATION_STORAGE,
      largeIncomeThresholdByCurrency: {},
      perApp: {},
    });

    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    vi.useRealTimers();
  });

  it("renders setup empty state when history is off and navigates to Settings", async () => {
    const onOpenSettings = vi.fn();
    await act(async () => {
      root.render(<MoneyView hwSerial="HW1" onOpenSettings={onOpenSettings} />);
    });
    await flush();

    expect(container.textContent).toContain("Set up Money tracking");
    const btn = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Open Settings"),
    );
    expect(btn).toBeTruthy();

    await act(async () => {
      btn!.click();
    });
    expect(onOpenSettings).toHaveBeenCalledTimes(1);
    expect(container.textContent).not.toContain("Export CSV");
  });

  it("excludes transfers and debt payments from totals, switches currencies, shows large income strip, and exposes accessible summaries", async () => {
    useAppStore.getState().setNotificationStorage(enabledStorage({ IDR: 1_000_000 }));

    const snap: MoneyVaultSnapshot = {
      transactions: [
        makeTx({
          id: "in_big",
          direction: "in",
          amountMinor: 2_500_000_00,
          currency: "IDR",
          category: "Salary",
        }),
        makeTx({
          id: "out_groceries",
          direction: "out",
          amountMinor: 120_000_00,
          currency: "IDR",
          category: "Groceries",
        }),
        makeTx({
          id: "out_tr",
          direction: "out",
          amountMinor: 500_000_00,
          currency: "IDR",
          classification: "transfer",
          category: "Transfer",
        }),
        makeTx({
          id: "out_debt",
          direction: "out",
          amountMinor: 300_000_00,
          currency: "IDR",
          classification: "debt_payment",
          category: "Debt payment",
        }),
        makeTx({
          id: "usd_coffee",
          direction: "out",
          amountMinor: 15_50,
          currency: "USD",
          category: "Coffee",
        }),
      ],
      liabilityEvents: [],
      subAccountNicknames: {},
      currencies: ["IDR", "USD"],
      ruleWarnings: [],
    };
    mockPhoneGetTransactions.mockResolvedValue(snap);

    await act(async () => {
      root.render(<MoneyView hwSerial="HW1" />);
    });
    await flush();

    // IDR totals exclude transfer (500k) and debt_payment (300k)
    expect(container.textContent).toContain("IDR 2,500,000");
    expect(container.textContent).toContain("IDR 120,000");
    expect(container.textContent).toContain("+IDR 2,380,000");

    // Large income strip visible
    const largeSection = container.querySelector('section[aria-label="Large income"]');
    expect(largeSection).toBeTruthy();
    expect(largeSection?.textContent).toContain("Large income");

    // Accessible chart and category summaries
    const chartSection = container.querySelector('section[aria-label^="Daily money in and out"]');
    expect(chartSection).toBeTruthy();
    const catSection = container.querySelector('section[aria-label^="Spending by category"]');
    expect(catSection).toBeTruthy();

    // Disclaimer present, no Export CSV button or Cash-flow toggle
    expect(container.textContent).toContain(
      "Estimate only, from your apps' notifications and what you add by hand.",
    );
    expect(container.textContent).not.toContain("Export CSV");
    expect(container.textContent).not.toContain("Cash flow");

    // Switch currency to USD
    const usdBtn = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent?.trim() === "USD",
    );
    expect(usdBtn).toBeTruthy();
    await act(async () => {
      usdBtn!.click();
    });
    await flush();

    expect(container.textContent).toContain("USD 15.50");
    expect(container.querySelector('section[aria-label="Large income"]')).toBeNull();
  });

  it("shows review pill count, filters to review items, and runs every review action updating the UI", async () => {
    useAppStore.getState().setNotificationStorage(enabledStorage());

    const vaTx1 = makeTx({
      id: "va_1",
      timestampMs: Date.now() - 1_000,
      direction: "out",
      amountMinor: 200_000_00,
      classification: "possible_transfer",
      transferHint: "virtual_account",
      category: "Transfer",
    });
    const vaTx2 = makeTx({
      id: "va_2",
      timestampMs: Date.now() - 2_000,
      direction: "out",
      amountMinor: 100_000_00,
      classification: "possible_transfer",
      transferHint: "virtual_account",
      category: "Transfer",
    });
    const vaTx3 = makeTx({
      id: "va_3",
      timestampMs: Date.now() - 3_000,
      direction: "out",
      amountMinor: 50_000_00,
      classification: "possible_transfer",
      transferHint: "virtual_account",
      category: "Transfer",
    });
    const billEv = makeBillPaid({ id: "ev_1" });

    let currentSnap: MoneyVaultSnapshot = {
      transactions: [vaTx1, vaTx2, vaTx3],
      liabilityEvents: [billEv],
      subAccountNicknames: {},
      currencies: ["IDR"],
      ruleWarnings: [],
    };
    mockPhoneGetTransactions.mockImplementation(async () => currentSnap);
    mockPhoneApplyTransactionCorrection.mockImplementation(
      async (txId: unknown, cls: unknown) => {
        currentSnap = {
          ...currentSnap,
          transactions: currentSnap.transactions.map((t) =>
            t.id === txId ? { ...t, classification: cls as StoredTransaction["classification"] } : t,
          ),
        };
        return { updatedCount: 1 };
      },
    );
    mockPhoneResolveLiabilityEvent.mockImplementation(async (evId: unknown) => {
      currentSnap = {
        ...currentSnap,
        liabilityEvents: currentSnap.liabilityEvents.map((e) =>
          e.id === evId ? { ...e, status: "ignored" } : e,
        ),
      };
      return {};
    });

    await act(async () => {
      root.render(<MoneyView hwSerial="HW1" />);
    });
    await flush();

    // 3 possible transfers + 1 unmatched bill_paid = 4 items to review
    const reviewPill = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("4 items to review"),
    );
    expect(reviewPill).toBeTruthy();

    // Click review pill to filter list
    await act(async () => {
      reviewPill!.click();
    });
    await flush();
    expect(reviewPill?.getAttribute("aria-pressed")).toBe("true");

    // 1) Mark as transfer (va_1) -> leaves review queue and totals drop by 200k (350k -> 150k)
    const markTransferBtns = Array.from(container.querySelectorAll("button")).filter(
      (b) => b.textContent?.trim() === "Mark as transfer",
    );
    await act(async () => {
      markTransferBtns[0].click();
    });
    await flush();
    expect(mockPhoneApplyTransactionCorrection).toHaveBeenCalledWith(
      "va_1",
      "transfer",
      null,
      false,
    );
    expect(container.textContent).toContain("3 items to review");
    expect(container.textContent).toContain("IDR 150,000");

    // 2) Mark as debt payment (va_2) -> leaves review queue and totals drop by 100k (150k -> 50k)
    const markDebtBtns = Array.from(container.querySelectorAll("button")).filter(
      (b) => b.textContent?.trim() === "Mark as debt payment",
    );
    await act(async () => {
      markDebtBtns[0].click();
    });
    await flush();
    expect(mockPhoneApplyTransactionCorrection).toHaveBeenCalledWith(
      "va_2",
      "debt_payment",
      null,
      false,
    );
    expect(container.textContent).toContain("2 items to review");
    expect(container.textContent).toContain("IDR 50,000");

    // 3) Keep as expense (va_3) -> leaves review queue, stays in totals (50k)
    const keepExpenseBtns = Array.from(container.querySelectorAll("button")).filter(
      (b) => b.textContent?.trim() === "Keep as expense",
    );
    await act(async () => {
      keepExpenseBtns[0].click();
    });
    await flush();
    expect(mockPhoneApplyTransactionCorrection).toHaveBeenCalledWith(
      "va_3",
      "normal",
      null,
      false,
    );
    expect(container.textContent).toContain("1 item to review");
    expect(container.textContent).toContain("IDR 50,000");

    // 4) Dismiss bill_paid -> queue empties
    const dismissBtn = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent?.trim() === "Dismiss",
    );
    expect(dismissBtn).toBeTruthy();
    await act(async () => {
      dismissBtn!.click();
    });
    await flush();
    expect(mockPhoneResolveLiabilityEvent).toHaveBeenCalledWith("ev_1", null, true);
    expect(container.textContent).not.toContain("items to review");
    expect(container.textContent).not.toContain("item to review");
  });

  it("paginates rows after 50 items with a Show more button", async () => {
    useAppStore.getState().setNotificationStorage(enabledStorage());
    const txs = Array.from({ length: 55 }, (_, i) =>
      makeTx({
        id: `tx_page_${i}`,
        category: `Item ${i + 1}`,
        amountMinor: 10_000_00,
        timestampMs: Date.now() - (i + 1) * 1000,
      }),
    );
    mockPhoneGetTransactions.mockResolvedValue({
      transactions: txs,
      liabilityEvents: [],
      subAccountNicknames: {},
      currencies: ["IDR"],
      ruleWarnings: [],
    });

    await act(async () => {
      root.render(<MoneyView hwSerial="HW1" />);
    });
    await flush();

    expect(container.textContent).toContain("Item 50");
    expect(container.textContent).not.toContain("Item 55");
    const showMoreBtn = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Show more (5 remaining)"),
    );
    expect(showMoreBtn).toBeTruthy();

    await act(async () => {
      showMoreBtn!.click();
    });
    await flush();
    expect(container.textContent).toContain("Item 55");
  });
  describe("a tab left open across a day or month boundary", () => {
    const EMPTY = "No matching transactions in this period.";

    /** Shows one expense made a minute before `now`, with timers faked too. */
    async function openAt(now: Date) {
      vi.useFakeTimers();
      vi.setSystemTime(now);
      useAppStore.getState().setNotificationStorage(enabledStorage());
      mockPhoneGetTransactions.mockResolvedValue({
        transactions: [makeTx({ timestampMs: Date.now() - 60_000 })],
        liabilityEvents: [],
        subAccountNicknames: {},
        currencies: ["IDR"],
        ruleWarnings: [],
      });
      await act(async () => {
        root.render(<MoneyView hwSerial="HW1" />);
      });
      await flush();
      expect(container.textContent).not.toContain(EMPTY);
    }

    const pass = (ms: number) =>
      act(async () => {
        await vi.advanceTimersByTimeAsync(ms);
      });

    it("rolls the Today totals over at midnight, and again the next night", async () => {
      await openAt(new Date(2026, 5, 15, 23, 59, 59));
      const today = Array.from(container.querySelectorAll("button")).find(
        (b) => b.textContent?.trim() === "Today",
      );
      await act(async () => {
        today!.click();
      });
      expect(container.textContent).toContain("IDR 120,000");

      await pass(2_000);
      expect(container.textContent).toContain(EMPTY);

      // Re-armed: an expense of the new day leaves Today at the following midnight.
      mockPhoneGetTransactions.mockResolvedValue({
        transactions: [makeTx({ id: "new", timestampMs: Date.now() })],
        liabilityEvents: [],
        subAccountNicknames: {},
        currencies: ["IDR"],
        ruleWarnings: [],
      });
      await act(async () => {
        root.render(<MoneyView hwSerial="HW2" />);
      });
      await flush();
      expect(container.textContent).not.toContain(EMPTY);
      await pass(24 * 3600 * 1000);
      expect(container.textContent).toContain(EMPTY);
    });

    it("rolls the month totals over at a month end", async () => {
      await openAt(new Date(2026, 5, 30, 23, 59, 59));
      await pass(2_000);
      expect(container.textContent).toContain(EMPTY);
    });

    it.each([
      ["focus", () => window.dispatchEvent(new Event("focus"))],
      ["visibilitychange", () => document.dispatchEvent(new Event("visibilitychange"))],
    ])("catches up on %s after sleeping past the boundary", async (_name, wake) => {
      await openAt(new Date(2026, 5, 30, 22, 0));
      // Asleep: the clock jumps, no timer has fired.
      vi.setSystemTime(new Date(2026, 6, 1, 9, 0));
      await act(async () => {
        wake();
      });
      expect(container.textContent).toContain(EMPTY);
    });

    it("leaves no timer behind when closed", async () => {
      await openAt(new Date(2026, 5, 15, 12, 0));
      await act(async () => {
        root.render(<div />);
      });
      expect(vi.getTimerCount()).toBe(0);
    });
  });

  describe("the phone's Money", () => {
    const syncedStorage = (): NotificationStorageSettings => ({
      ...DEFAULT_NOTIFICATION_STORAGE,
      historyEnabled: true,
      perApp: {},
    });

    async function show() {
      await act(async () => {
        root.render(<MoneyView hwSerial="HW1" />);
      });
      await flush();
    }

    describe("rows only this PC has", () => {
      const status = (more: object) => ({
        state: "synced",
        phoneName: "Stand-in",
        lastBatchMs: Date.now(),
        phoneHasSources: true,
        pending: 0,
        older: 0,
        olderRefused: 0,
        adding: false,
        ...more,
      });
      const card = () => container.querySelector('[data-testid="money-older"]');
      const button = () => card()?.querySelector("button") ?? null;
      async function open(more: object) {
        useAppStore.getState().setNotificationStorage(syncedStorage());
        mockPhoneGetTransactions.mockResolvedValue({
          ...EMPTY,
          transactions: [makeTx()],
          currencies: ["IDR"],
        });
        mockPhoneLinkMoneyStatus.mockResolvedValue(status(more));
        await show();
      }
      // Braces: a returned function would be run as the test's cleanup.
      beforeEach(() => {
        mockPhoneLinkMoneyAdd.mockReset();
      });

      it("shows no card when the phone has everything", async () => {
        await open({});
        expect(card()).toBeNull();
      });

      it("offers to add them, in plural", async () => {
        await open({ older: 21 });
        expect(card()?.textContent).toContain("21 transactions are only on this PC");
        expect(card()?.textContent).toContain(
          "Add them to the phone and every PC paired with it shows the same Money. Nothing is removed here.",
        );
        expect(button()?.textContent).toBe("Add to the phone");
        expect(card()?.textContent).not.toContain("can't be added");
        expect(mockPhoneLinkMoneyAdd).not.toHaveBeenCalled();
      });

      it("uses the singular for one, and says how many cannot go", async () => {
        await open({ older: 1, olderRefused: 2 });
        expect(card()?.textContent).toContain("1 transaction is only on this PC");
        expect(card()?.textContent).toContain("Add it to the phone");
        expect(card()?.textContent).toContain("2 can't be added");
      });

      it("has no button when none can go", async () => {
        await open({ olderRefused: 1 });
        expect(card()?.textContent).toContain("1 can't be added");
        expect(button()).toBeNull();
      });

      it("is disabled while running and goes away when done", async () => {
        let done: (v?: unknown) => void = () => {};
        mockPhoneLinkMoneyAdd.mockReturnValue(new Promise((r) => (done = r)));
        await open({ older: 3 });
        await act(async () => button()?.click());
        expect(mockPhoneLinkMoneyAdd).toHaveBeenCalledWith("HW1");
        expect(button()?.textContent).toBe("Adding…");
        expect(button()?.disabled).toBe(true);
        mockPhoneLinkMoneyStatus.mockResolvedValue(status({}));
        await act(async () => done());
        await flush();
        expect(card()).toBeNull();
      });

      it("stays disabled for a send that was already running", async () => {
        await open({ older: 3, adding: true });
        expect(button()?.textContent).toBe("Adding…");
        expect(button()?.disabled).toBe(true);
      });

      it("keeps the card with the reason after a failure", async () => {
        mockPhoneLinkMoneyAdd.mockRejectedValue("The phone did not take them. Try again.");
        await open({ older: 3 });
        await act(async () => button()?.click());
        await flush();
        expect(card()?.textContent).toContain("The phone did not take them. Try again.");
        expect(button()?.textContent).toBe("Add to the phone");
        expect(button()?.disabled).toBe(false);
      });
    });

    it("says it is synced from the phone, with the time of the last batch", async () => {
      useAppStore.getState().setNotificationStorage(syncedStorage());
      mockPhoneGetTransactions.mockResolvedValue({
        ...EMPTY,
        transactions: [makeTx()],
        currencies: ["IDR"],
      });
      mockPhoneLinkMoneyStatus.mockResolvedValue({
        state: "synced",
        phoneName: "Stand-in",
        lastBatchMs: Date.now() - 5 * 60_000,
        phoneHasSources: true,
      });
      await show();
      const line = container.querySelector('[data-testid="money-link-status"]');
      expect(line?.textContent).toMatch(/^Synced from the phone · /);
      expect(container.textContent).not.toContain("Set up Money tracking");
    });

    it("never asks for setup when the phone does not send Money", async () => {
      mockPhoneGetTransactions.mockResolvedValue(EMPTY);
      mockPhoneLinkMoneyStatus.mockResolvedValue({
        state: "notSent",
        phoneName: "Stand-in",
        lastBatchMs: null,
        phoneHasSources: false,
      });
      await show();
      expect(container.textContent).not.toContain("Set up Money tracking");
    });

    it("says the phone is offline and when it last synced", async () => {
      useAppStore.getState().setNotificationStorage(syncedStorage());
      mockPhoneGetTransactions.mockResolvedValue({
        ...EMPTY,
        transactions: [makeTx()],
        currencies: ["IDR"],
      });
      mockPhoneLinkMoneyStatus.mockResolvedValue({
        state: "offline",
        phoneName: "Stand-in",
        lastBatchMs: Date.now() - 3 * 3_600_000,
        phoneHasSources: true,
      });
      await show();
      const line = container.querySelector('[data-testid="money-link-status"]');
      expect(line?.textContent).toMatch(/^Phone is offline, last synced /);
    });

    it.each([
      [1, "1 change waits for the phone"],
      [3, "3 changes wait for the phone"],
      [0, null],
    ])("shows %i pending changes for a phone that did not take them yet", async (pending, text) => {
      useAppStore.getState().setNotificationStorage(syncedStorage());
      mockPhoneGetTransactions.mockResolvedValue({
        ...EMPTY,
        transactions: [makeTx()],
        currencies: ["IDR"],
      });
      mockPhoneLinkMoneyStatus.mockResolvedValue({
        state: "offline",
        phoneName: "Stand-in",
        lastBatchMs: Date.now() - 3_600_000,
        phoneHasSources: true,
        pending,
      });
      await show();
      const line = container.querySelector('[data-testid="money-pending"]');
      expect(line?.textContent ?? null).toBe(text);
    });

    it("never asks a PC with synced rows to set up Money tracking", async () => {
      // This PC has no sources of its own; the rows are the phone's.
      useAppStore.getState().setNotificationStorage(syncedStorage());
      mockPhoneGetTransactions.mockResolvedValue({
        ...EMPTY,
        transactions: [makeTx()],
        currencies: ["IDR"],
      });
      await show();
      expect(container.textContent).not.toContain("Set up Money tracking");
      expect(container.textContent).toContain("Money in");
    });

    it("waits for a phone that has sources instead of asking for setup", async () => {
      useAppStore.getState().setNotificationStorage(syncedStorage());
      mockPhoneGetTransactions.mockResolvedValue(EMPTY);
      mockPhoneLinkMoneyStatus.mockResolvedValue({
        state: "waiting",
        phoneName: "Stand-in",
        lastBatchMs: null,
        phoneHasSources: true,
      });
      await show();
      expect(container.textContent).not.toContain("Set up Money tracking");
      expect(container.textContent).toContain("Waiting for the phone");
    });

    it("shows the phone's rows with saving off on this PC, never the setup page", async () => {
      useAppStore.getState().setNotificationStorage(DEFAULT_NOTIFICATION_STORAGE);
      mockPhoneGetTransactions.mockResolvedValue({
        ...EMPTY,
        transactions: [makeTx()],
        currencies: ["IDR"],
      });
      await show();
      expect(mockPhoneGetTransactions).toHaveBeenCalledWith({ hwSerial: "HW1" });
      expect(container.textContent).toContain("Money in");
      expect(container.textContent).toContain("Example Bank");
      expect(container.textContent).not.toContain("Set up Money tracking");
    });

    it("highlights a phone's income by the phone's limit, not this PC's", async () => {
      useAppStore.getState().setNotificationStorage(DEFAULT_NOTIFICATION_STORAGE);
      mockPhoneGetTransactions.mockResolvedValue({
        ...EMPTY,
        transactions: [makeTx({ id: "t1", direction: "in", amountMinor: 600_000, scale: 2 })],
        currencies: ["IDR"],
        phoneLargeIncomeById: { t1: 500_000 },
      });
      await show();
      expect(container.querySelector('[aria-label="Large income"]')).not.toBeNull();
    });

    it("does not show the setup page while the phone's answer is on its way", async () => {
      useAppStore.getState().setNotificationStorage(DEFAULT_NOTIFICATION_STORAGE);
      mockPhoneGetTransactions.mockResolvedValue(EMPTY);
      let answer: (status: unknown) => void = () => {};
      mockPhoneLinkMoneyStatus.mockReturnValue(new Promise((r) => (answer = r)));
      await show();
      expect(container.textContent).not.toContain("Set up Money tracking");
      await act(async () =>
        answer({ state: "waiting", phoneName: "Stand-in", lastBatchMs: null, phoneHasSources: false }),
      );
      await flush();
      expect(container.textContent).not.toContain("Set up Money tracking");
      expect(container.textContent).toContain("Waiting for the phone");
    });

    it("does not flash the setup page when another phone is selected", async () => {
      useAppStore.getState().setNotificationStorage(DEFAULT_NOTIFICATION_STORAGE);
      mockPhoneGetTransactions.mockResolvedValue(EMPTY);
      await show();
      expect(container.textContent).toContain("Set up Money tracking");
      // The next phone's rows are still on their way.
      mockPhoneGetTransactions.mockReturnValue(new Promise(() => {}));
      await act(async () => {
        root.render(<MoneyView hwSerial="HW2" />);
      });
      await flush();
      expect(container.textContent).not.toContain("Set up Money tracking");
    });

    it("tells a phone with a connected Companion to choose sources on the phone", async () => {
      useAppStore.getState().setNotificationStorage(DEFAULT_NOTIFICATION_STORAGE);
      mockPhoneGetTransactions.mockResolvedValue(EMPTY);
      mockPhoneLinkMoneyStatus.mockResolvedValue({
        state: "noSources",
        phoneName: "Stand-in",
        lastBatchMs: null,
        phoneHasSources: false,
      });
      await act(async () => {
        root.render(<MoneyView hwSerial="HW1" companion onOpenSettings={() => {}} />);
      });
      await flush();
      expect(container.textContent).toContain("Set up Money tracking");
      expect(container.textContent).toContain("Companion app on the phone");
      expect(container.textContent).not.toContain("turned off");
      expect(container.textContent).not.toContain("Open Settings");
    });

    it("still asks to set up Money tracking when saving is off and the phone has no sources", async () => {
      useAppStore.getState().setNotificationStorage(DEFAULT_NOTIFICATION_STORAGE);
      mockPhoneLinkMoneyStatus.mockResolvedValue({
        state: "noSources",
        phoneName: "Stand-in",
        lastBatchMs: null,
        phoneHasSources: false,
        pending: 0,
      });
      await show();
      expect(container.textContent).toContain("Set up Money tracking");
      expect(container.textContent).not.toContain("Saving is off on this PC");
    });

    it("tells a phone that is too old, or has no sources, instead of showing nothing", async () => {
      useAppStore.getState().setNotificationStorage(enabledStorage());
      mockPhoneGetTransactions.mockResolvedValue(EMPTY);
      mockPhoneLinkMoneyStatus.mockResolvedValue({
        state: "tooOld",
        phoneName: "Stand-in",
        lastBatchMs: null,
        phoneHasSources: false,
      });
      await show();
      expect(container.textContent).toContain("too old");
    });

    it("still asks for setup when neither side has a source and there are no rows", async () => {
      useAppStore.getState().setNotificationStorage(syncedStorage());
      mockPhoneGetTransactions.mockResolvedValue(EMPTY);
      await show();
      expect(container.textContent).toContain("Set up Money tracking");
    });
  });
  describe("rows added by hand (SPEC-41)", () => {
    const paired = {
      state: "synced",
      phoneName: "Stand-in",
      lastBatchMs: 1,
      phoneHasSources: true,
      pending: 0,
      canAdd: true,
      notAccepted: 0,
    };

    function handTx(overrides: Partial<StoredTransaction> = {}): StoredTransaction {
      return makeTx({
        id: "manual-0123456789abcdef0123456789abcdef",
        package: "anyleap.manual",
        sourceId: "hand",
        appLabel: "Added by hand",
        sourceType: "ewallet",
        amountMinor: 3_200_000,
        category: "Food",
        note: "Lunch, cash",
        timestampMs: new Date(2026, 5, 15, 9, 30, 42, 500).getTime(),
        ...overrides,
      });
    }

    beforeEach(() => {
      mockPhoneLinkMoneyPut.mockReset();
      mockPhoneLinkMoneyPut.mockResolvedValue(undefined);
      mockPhoneLinkMoneyRemove.mockReset();
      mockPhoneLinkMoneyRemove.mockResolvedValue(undefined);
      mockPhoneLinkMoneyStatus.mockResolvedValue(paired);
      mockPhoneGetTransactions.mockResolvedValue({
        ...EMPTY,
        transactions: [handTx(), makeTx({ category: "Transport" })],
        currencies: ["IDR"],
      });
    });

    async function show() {
      await act(async () => {
        root.render(<MoneyView hwSerial="HW1" />);
      });
      await flush();
    }

    // Within the dialog while it is open: the page has its own "In" and "Out".
    const button = (name: string) =>
      Array.from((dialog() ?? container).querySelectorAll("button")).find(
        (b) => (b.getAttribute("aria-label") ?? b.textContent ?? "").trim().startsWith(name),
      );
    const dialog = () => container.querySelector("dialog");
    const field = (label: string) => {
      const found = Array.from(container.querySelectorAll("label")).find((l) =>
        l.textContent?.startsWith(label),
      );
      return document.getElementById(found!.htmlFor) as HTMLInputElement;
    };
    async function type(label: string, value: string) {
      const input = field(label);
      await act(async () => {
        const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
        set.call(input, value);
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
    }
    async function click(name: string) {
      await act(async () => {
        button(name)!.click();
      });
      await flush();
    }
    const submit = async () => {
      await act(async () => {
        dialog()!.querySelector("form")!.requestSubmit();
      });
      await flush();
    };
    const sent = () => mockPhoneLinkMoneyPut.mock.calls[0] as [string, Record<string, unknown>];

    it("shows the note, says Added by hand, and offers Edit for such rows only", async () => {
      await show();
      expect(container.textContent).toContain("Lunch, cash");
      expect(container.textContent).not.toContain("E-wallet");
      expect(
        Array.from(container.querySelectorAll("option")).map((o) => o.textContent),
      ).toContain("Added by hand");
      expect(
        Array.from(container.querySelectorAll("button")).filter((b) => b.textContent === "Edit"),
      ).toHaveLength(1);
    });

    it("sends a new transaction with the values as typed", async () => {
      await show();
      await click("Add");
      expect(dialog()?.textContent).toContain("Add transaction");
      expect(field("Currency").value).toBe("IDR");
      expect(field("Date and time").value).toBe("2026-06-15T12:00");
      await type("Amount", "32.000");
      await type("Category", " Food ");
      await type("Date and time", "2026-06-14T18:05");
      await submit();
      expect(sent()).toEqual([
        "HW1",
        {
          id: "",
          direction: "out",
          amountMinor: 3_200_000,
          currency: "IDR",
          category: "Food",
          note: "",
          timestampMs: new Date(2026, 5, 14, 18, 5).getTime(),
        },
      ]);
      expect(dialog()).toBeNull();
      expect(mockPhoneGetTransactions.mock.calls.length).toBeGreaterThan(1);
    });

    it("sends money in with decimals and the time it was opened", async () => {
      await show();
      await click("Add");
      await click("In");
      await type("Amount", "32,5");
      await type("Category", "Gift");
      await type("Note", "cash");
      await submit();
      expect(sent()[1]).toMatchObject({
        direction: "in",
        amountMinor: 3_250,
        note: "cash",
        timestampMs: new Date(2026, 5, 15, 12, 0).getTime(),
      });
    });

    it("says what is wrong beside the field and sends nothing", async () => {
      await show();
      await click("Add");
      await type("Amount", "3.2000");
      await submit();
      expect(mockPhoneLinkMoneyPut).not.toHaveBeenCalled();
      const amount = field("Amount");
      expect(amount.getAttribute("aria-invalid")).toBe("true");
      const said = document.getElementById(amount.getAttribute("aria-describedby")!);
      expect(said?.textContent).toContain("amount");
      expect(field("Category").getAttribute("aria-invalid")).toBe("true");
      expect(document.activeElement).toBe(amount);
    });

    it("edits a row, keeping its id and the time to the millisecond", async () => {
      await show();
      await click("Edit");
      expect(dialog()?.textContent).toContain("Edit transaction");
      expect(field("Amount").value).toBe("32,000");
      expect(field("Note").value).toBe("Lunch, cash");
      await type("Amount", "40.000");
      await submit();
      expect(sent()[1]).toMatchObject({
        id: handTx().id,
        amountMinor: 4_000_000,
        note: "Lunch, cash",
        timestampMs: handTx().timestampMs,
      });
    });

    it("groups the amount as it is typed, keeping the cursor, and tidies it on leaving", async () => {
      await show();
      await click("Edit");
      const amount = field("Amount");
      // A "9" typed after the "4" of "4,850".
      await type("Amount", "4,850");
      await act(async () => {
        const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
        set.call(amount, "49,850");
        amount.setSelectionRange(2, 2);
        amount.dispatchEvent(new Event("input", { bubbles: true }));
      });
      expect([amount.value, amount.selectionStart]).toEqual(["49,850", 2]);
      await type("Amount", "4850000");
      expect([amount.value, amount.selectionStart]).toEqual(["4,850,000", 9]);
      await type("Amount", "4.850.000");
      expect(amount.value).toBe("4.850.000");
      await act(async () => {
        amount.focus();
        amount.blur();
      });
      expect(amount.value).toBe("4,850,000");
    });

    it("sends no note for a row whose note is not known here, unless one is typed", async () => {
      mockPhoneGetTransactions.mockResolvedValue({
        ...EMPTY,
        transactions: [handTx({ note: undefined })],
        currencies: ["IDR"],
      });
      await show();
      await click("Edit");
      await submit();
      expect(sent()[1].note).toBeNull();
      mockPhoneLinkMoneyPut.mockClear();
      await click("Edit");
      await type("Note", "new");
      await submit();
      expect(sent()[1].note).toBe("new");
    });

    it("clears a note the row has when the field is emptied", async () => {
      await show();
      await click("Edit");
      await type("Note", "");
      await submit();
      expect(sent()[1].note).toBe("");
    });

    it("deletes only on the second click", async () => {
      await show();
      await click("Edit");
      await click("Delete");
      expect(mockPhoneLinkMoneyRemove).not.toHaveBeenCalled();
      await click("Click again to delete");
      expect(mockPhoneLinkMoneyRemove).toHaveBeenCalledWith("HW1", handTx().id);
      expect(dialog()).toBeNull();
    });

    it("starts on the amount, and Escape closes it and returns the focus", async () => {
      await show();
      const opener = button("Add")!;
      opener.focus();
      await click("Add");
      expect(document.activeElement).toBe(field("Amount"));
      await act(async () => {
        dialog()!.dispatchEvent(new Event("cancel", { cancelable: true }));
      });
      expect(dialog()).toBeNull();
      expect(document.activeElement).toBe(opener);
      expect(mockPhoneLinkMoneyPut).not.toHaveBeenCalled();
    });

    it("keeps the dialog open and says why when the change is not taken", async () => {
      mockPhoneLinkMoneyPut.mockRejectedValue("Money is turned off for this PC on the phone.");
      await show();
      await click("Add");
      await type("Amount", "5");
      await type("Category", "Food");
      await submit();
      expect(dialog()?.querySelector('[role="alert"]')?.textContent).toContain("turned off");
    });

    it("is disabled with the reason for an old Companion, and for Money that is off", async () => {
      mockPhoneLinkMoneyStatus.mockResolvedValue({ ...paired, canAdd: false });
      await show();
      expect(button("Add")!.disabled).toBe(true);
      expect(button("Edit")!.disabled).toBe(true);
      expect(container.textContent).toContain(
        "Update the Companion on the phone to add transactions here.",
      );
      await act(async () => {
        root.unmount();
      });
      root = createRoot(container);
      mockPhoneLinkMoneyStatus.mockResolvedValue({ ...paired, state: "notSent", canAdd: false });
      await show();
      expect(button("Add")!.disabled).toBe(true);
      expect(container.textContent).toContain("Money is turned off for this PC on the phone.");
      expect(container.textContent).not.toContain("Update the Companion");
    });

    it("has no Add without a paired Companion", async () => {
      mockPhoneLinkMoneyStatus.mockResolvedValue({ ...paired, state: "none", phoneName: null });
      await show();
      expect(button("Add")).toBeUndefined();
      expect(button("Edit")).toBeUndefined();
    });

    it("offers Add on the page that asks for setup too", async () => {
      mockPhoneGetTransactions.mockResolvedValue(EMPTY);
      mockPhoneLinkMoneyStatus.mockResolvedValue({ ...paired, phoneHasSources: false });
      await show();
      expect(container.textContent).toContain("Set up Money tracking");
      await click("Add");
      expect(field("Currency").value).toBe("IDR");
    });

    it("says how many added rows the phone did not accept, and nothing typed", async () => {
      mockPhoneLinkMoneyStatus.mockResolvedValue({ ...paired, notAccepted: 1 });
      mockPhoneGetTransactions.mockResolvedValue({ ...EMPTY, transactions: [makeTx()] });
      await show();
      expect(
        container.querySelector('[data-testid="money-not-accepted"]')?.textContent,
      ).toBe("The phone did not accept a transaction you added.");
    });
  });
});
