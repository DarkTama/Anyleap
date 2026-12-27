import { describe, expect, it } from "vitest";
import {
  buildSourceOptions,
  buildUnifiedFeedRows,
  computeCategoryBreakdown,
  computeDailyInOutSeries,
  computePeriodTotals,
  countActiveMoneyApps,
  countReviewItems,
  findLargeIncomes,
  formatCategoryAriaSummary,
  formatDailyChartAriaSummary,
  formatMinorAmount,
  getSubAccountDisplayLabel,
  moneyPendingLine,
  amountText,
  parseAmount,
  groupAmount,
  tidyAmount,
  moneyStatusLine,
  needsMoneySetup,
  pickPrimaryCurrency,
} from "./moneySummary";
import { DEFAULT_NOTIFICATION_STORAGE, type NotificationStorageSettings } from "./notificationStorage";
import type { LiabilityEvent, MoneyVaultSnapshot, StoredTransaction } from "@/types/phone";
import sharedCases from "./testdata/money_summary_cases.json";
import amountCases from "./amountCases.txt?raw";

function makeTx(overrides: Partial<StoredTransaction> = {}): StoredTransaction {
  return {
    id: "tx_1",
    dedupeId: "HW1::k1::100",
    hwSerial: "HW1",
    package: "com.example.bank",
    sourceId: "src_bank_1",
    appLabel: "Example Bank",
    sourceType: "bank",
    subAccount: null,
    direction: "out",
    amountMinor: 10_000_00,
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
    timestampMs: new Date(2026, 10, 26, 10, 0, 0).getTime(),
    ruleId: "r1",
    ...overrides,
  };
}

function makeBillPaid(overrides: Partial<LiabilityEvent> = {}): LiabilityEvent {
  return {
    id: "le_1",
    dedupeId: "HW1::k2::100",
    hwSerial: "HW1",
    package: "com.example.shop",
    sourceId: "src_cc_1",
    appLabel: "Example Shop",
    sourceType: "credit_card",
    eventType: "bill_paid",
    subAccount: "sa_abc",
    status: "unmatched_needs_review",
    linkedTxId: null,
    resolvedAmountMinor: null,
    resolvedCurrency: null,
    scale: null,
    manualLocked: false,
    duplicateOf: null,
    timestampMs: new Date(2026, 10, 26, 11, 0, 0).getTime(),
    ruleId: "r_bill",
    ...overrides,
  };
}

describe("moneySummary (SPEC-33 Phase 3)", () => {
  const nowMs = new Date(2026, 10, 26, 15, 0, 0).getTime();

  it("excludes transfers, debt payments, repayments received, and ignored rows while counting CC/paylater purchases", () => {
    const txs: StoredTransaction[] = [
      makeTx({ id: "in1", direction: "in", amountMinor: 500_000_00, category: "Income" }),
      makeTx({ id: "out_bank", direction: "out", amountMinor: 100_000_00, category: "Food" }),
      makeTx({
        id: "out_cc",
        package: "com.example.shop",
        sourceType: "credit_card",
        direction: "out",
        amountMinor: 50_000_00,
        category: "Shopping",
      }),
      makeTx({
        id: "out_pl",
        package: "com.example.wallet",
        sourceType: "paylater",
        direction: "out",
        amountMinor: 25_000_00,
        category: "Bills",
      }),
      makeTx({
        id: "tr_out",
        direction: "out",
        amountMinor: 200_000_00,
        classification: "transfer",
      }),
      makeTx({
        id: "tr_in",
        direction: "in",
        amountMinor: 200_000_00,
        classification: "transfer",
      }),
      makeTx({
        id: "debt_out",
        direction: "out",
        amountMinor: 150_000_00,
        classification: "debt_payment",
      }),
      makeTx({
        id: "rep_in",
        sourceType: "credit_card",
        direction: "in",
        amountMinor: 150_000_00,
        classification: "repayment_received",
      }),
      makeTx({
        id: "ign",
        direction: "out",
        amountMinor: 999_000_00,
        classification: "ignored",
      }),
    ];

    const totals = computePeriodTotals(txs, "IDR", "today", nowMs);
    expect(totals.inMinor).toBe(500_000_00);
    expect(totals.inCount).toBe(1);
    expect(totals.outMinor).toBe(175_000_00);
    expect(totals.outCount).toBe(3);
    expect(totals.netMinor).toBe(325_000_00);
  });

  it("keeps currencies separate and picks primary currency by frequency", () => {
    const snap: MoneyVaultSnapshot = {
      transactions: [
        makeTx({ id: "u1", currency: "USD", amountMinor: 25_00 }),
        makeTx({ id: "i1", currency: "IDR", amountMinor: 100_000_00 }),
        makeTx({ id: "i2", currency: "IDR", amountMinor: 200_000_00 }),
      ],
      liabilityEvents: [],
      subAccountNicknames: {},
      currencies: ["IDR", "USD"],
      ruleWarnings: [],
    };
    expect(pickPrimaryCurrency(snap)).toBe("IDR");
    expect(pickPrimaryCurrency(snap, "USD")).toBe("USD");
    expect(computePeriodTotals(snap.transactions, "USD", "month", nowMs).outMinor).toBe(25_00);
    expect(formatMinorAmount(2550, "USD", 2, "out")).toBe("-USD 25.50");
    expect(formatMinorAmount(120_000_00, "IDR", 2, "in")).toBe("+IDR 120,000");
  });

  it("compares the large income limit in whole currency, with the transaction's own scale", () => {
    const txs = [
      makeTx({ id: "just_under", direction: "in", amountMinor: 4_999_999_99, scale: 2 }),
      makeTx({ id: "small", direction: "in", amountMinor: 60_000_00, scale: 2 }),
      makeTx({ id: "at_limit", direction: "in", amountMinor: 5_000_000_00, scale: 2 }),
      makeTx({ id: "whole", direction: "in", amountMinor: 5_000_000, scale: 0 }),
    ];
    const ids = findLargeIncomes(txs, "IDR", "month", { IDR: 5_000_000 }, nowMs).map((t) => t.id);
    expect(ids).toEqual(expect.arrayContaining(["at_limit", "whole"]));
    expect(ids).toHaveLength(2);
  });

  it("marks a phone's rows by the phone's limit and the PC's rows by the PC's", () => {
    const txs = [
      // 6,000.00: over the phone's 5,000.00, under the PC's 10,000.
      makeTx({ id: "phone_over", direction: "in", amountMinor: 600_000, scale: 2 }),
      makeTx({ id: "phone_under", direction: "in", amountMinor: 400_000, scale: 2 }),
      makeTx({ id: "phone_whole", direction: "in", amountMinor: 5_000, scale: 0 }),
      makeTx({ id: "phone_no_limit", direction: "in", amountMinor: 90_000_000, scale: 2 }),
      makeTx({ id: "pc_over", direction: "in", amountMinor: 1_000_000, scale: 2 }),
      makeTx({ id: "pc_under", direction: "in", amountMinor: 600_000, scale: 2 }),
    ];
    const phone = {
      phone_over: 500_000,
      phone_under: 500_000,
      phone_whole: 500_000,
      phone_no_limit: 0,
    };
    const marked = (pc: Record<string, number>) =>
      findLargeIncomes(txs, "IDR", "month", pc, nowMs, phone)
        .map((t) => t.id)
        .sort();
    // The phone compares its limit with the amount as it is, whatever the row's scale.
    expect(marked({ IDR: 10_000 })).toEqual(["pc_over", "phone_over"]);
    expect(marked({})).toEqual(["phone_over"]);
  });

  it("finds large incomes at or above currency threshold and computes chart + category summaries", () => {
    const dayAgo = nowMs - 86_400_000;
    const txs = [
      makeTx({ id: "in_big", direction: "in", amountMinor: 2_000_000_00, category: "Salary" }),
      makeTx({ id: "in_small", direction: "in", amountMinor: 500_000_00, category: "Gift" }),
      makeTx({ id: "o1", direction: "out", amountMinor: 300_000_00, category: "Groceries" }),
      makeTx({ id: "o2", direction: "out", amountMinor: 100_000_00, category: "Transit", timestampMs: dayAgo }),
      makeTx({ id: "o_tr", direction: "out", amountMinor: 900_000_00, classification: "transfer", category: "Transfer" }),
    ];

    const large = findLargeIncomes(txs, "IDR", "month", { IDR: 2_000_000 }, nowMs);
    expect(large.map((t) => t.id)).toEqual(["in_big"]);

    const series = computeDailyInOutSeries(txs, "IDR", nowMs, 7);
    expect(series).toHaveLength(7);
    expect(series[6].inMinor).toBe(2_500_000_00);
    expect(series[6].outMinor).toBe(300_000_00);
    expect(series[5].outMinor).toBe(100_000_00);
    expect(formatDailyChartAriaSummary(series, "IDR")).toContain("IDR 2,500,000");
    expect(formatDailyChartAriaSummary(series, "IDR")).toContain("IDR 400,000");

    const cats = computeCategoryBreakdown(txs, "IDR", "month", nowMs);
    expect(cats.map((c) => [c.category, c.sharePct])).toEqual([
      ["Groceries", 75],
      ["Transit", 25],
    ]);
    expect(formatCategoryAriaSummary(cats, "IDR")).toContain("Groceries IDR 300,000 (75%)");
  });

  it("counts review items, distinguishes repeated sourceIds across packages, and formats sub_account labels", () => {
    const txs = [
      makeTx({ id: "pt1", package: "com.example.a", sourceId: "src_1", classification: "possible_transfer" }),
      makeTx({ id: "n1", package: "com.example.b", sourceId: "src_1", classification: "normal" }),
    ];
    const evs = [
      makeBillPaid({ id: "ev1", status: "unmatched_needs_review" }),
      makeBillPaid({ id: "ev2", status: "ignored", duplicateOf: "ev1" }),
    ];
    const snap: MoneyVaultSnapshot = {
      transactions: txs,
      liabilityEvents: evs,
      subAccountNicknames: { sa_1: "Everyday Card" },
      currencies: ["IDR"],
      ruleWarnings: [],
    };
    const storage: NotificationStorageSettings = {
      ...DEFAULT_NOTIFICATION_STORAGE,
      historyEnabled: true,
      perApp: {
        "com.example.a": {
          retention: "transactions",
          retentionDays: 30,
          sensitive: true,
          moneySources: [{ id: "src_1", type: "bank", ruleTemplate: "generic_bank", enabled: true }],
        },
        "com.example.b": {
          retention: "transactions",
          retentionDays: 30,
          sensitive: true,
          moneySources: [{ id: "src_1", type: "ewallet", ruleTemplate: "generic_ewallet", enabled: true }],
        },
      },
    };
    expect(countActiveMoneyApps(storage)).toBe(2);
    expect(countReviewItems(txs, evs, "IDR")).toBe(2);

    const opts = buildSourceOptions(storage, snap);
    expect(opts.map((o) => o.compositeId)).toContain("com.example.a::src_1");
    expect(opts.map((o) => o.compositeId)).toContain("com.example.b::src_1");

    const rows = buildUnifiedFeedRows(snap, "IDR", "month", "needs_review", "all", nowMs);
    expect(rows).toHaveLength(2);

    expect(getSubAccountDisplayLabel("sa_1", snap.subAccountNicknames, ["sa_1", "sa_2"])).toBe("Everyday Card");
    expect(getSubAccountDisplayLabel("sa_2", snap.subAccountNicknames, ["sa_1", "sa_2"])).toBe("Card #2");
  });
});

// The phone's Money book (crates/anyleap-proto) computes the same figures from the same cases.
describe("shared summary cases", () => {
  type Dir = "all" | "in" | "out" | "transfers" | "debt_payment" | "needs_review";
  const local = (wall: string): number => {
    const [d, t] = wall.split(" ");
    const [y, m, day] = d.split("-").map(Number);
    const [h, mi] = t.split(":").map(Number);
    return new Date(y, m - 1, day, h, mi).getTime();
  };

  for (const c of sharedCases.cases) {
    it(c.name, () => {
      const nowMs = local(c.now);
      const transactions = c.transactions.map((t) =>
        makeTx({
          id: t.id,
          direction: t.dir as "in" | "out",
          amountMinor: t.amount,
          currency: t.currency,
          classification: t.class as StoredTransaction["classification"],
          category: t.category,
          manualCategory: t.manualCategory,
          timestampMs: local(t.at),
        }),
      );
      const liabilityEvents = c.events
        .map((e) =>
          makeBillPaid({
            subAccount: null,
            id: e.id,
            status: e.status as LiabilityEvent["status"],
            duplicateOf: e.duplicateOf,
            timestampMs: local(e.at),
          }),
        )
        .filter((e) => !e.duplicateOf);
      const currencies = [
        ...new Set(
          transactions.filter((t) => t.classification !== "ignored").map((t) => t.currency),
        ),
      ].sort();
      // The shared cases give the limit in minor units (the phone's engine); the PC setting is
      // whole currency.
      const wholeLimits = Object.fromEntries(
        Object.entries(c.largeIncome as Record<string, number>).map(([k, v]) => [k, v / 100]),
      );
      const snapshot: MoneyVaultSnapshot = {
        transactions,
        liabilityEvents,
        subAccountNicknames: {},
        currencies,
        ruleWarnings: [],
      };
      const period = c.period as "today" | "week" | "month";
      const currency = pickPrimaryCurrency(snapshot, c.currency);
      const totals = computePeriodTotals(transactions, currency, period, nowMs);
      const daily = computeDailyInOutSeries(transactions, currency, nowMs, 7);
      const rows = (dir: Dir) =>
        buildUnifiedFeedRows(snapshot, currency, period, dir, "all", nowMs).map((r) => r.id);
      const expected = c.expect;

      expect(currency).toBe(expected.currency);
      expect([totals.inMinor, totals.inCount]).toEqual(expected.totals.in);
      expect([totals.outMinor, totals.outCount]).toEqual(expected.totals.out);
      expect([totals.netMinor, totals.netCount]).toEqual(expected.totals.net);
      expect(countReviewItems(transactions, liabilityEvents, currency)).toBe(expected.review);
      expect(
        findLargeIncomes(transactions, currency, period, wholeLimits, nowMs).map((t) => t.id),
      ).toEqual(expected.largeIncomeIds);
      // The same as rows a phone sent: its minor-unit limit, and nothing set on this PC.
      const phoneLimits = Object.fromEntries(
        transactions.map((t) => [
          t.id,
          (c.largeIncome as Record<string, number>)[t.currency] ?? 0,
        ]),
      );
      expect(
        findLargeIncomes(transactions, currency, period, {}, nowMs, phoneLimits).map((t) => t.id),
      ).toEqual(expected.largeIncomeIds);
      expect(daily.map((d) => [d.dateKey, d.inMinor, d.outMinor])).toEqual(
        expected.daily.map(([k, i, o]) => [k, i, o]),
      );
      expect(
        computeCategoryBreakdown(transactions, currency, period, nowMs).map((x) => [
          x.category,
          x.totalMinor,
          x.count,
          x.sharePct,
        ]),
      ).toEqual(expected.categories);
      for (const [dir, ids] of Object.entries(expected.rows)) {
        expect(rows(dir as Dir), dir).toEqual(ids);
      }
    });
  }
});

describe("the phone's Money status lines", () => {
  const now = new Date(2026, 5, 15, 12, 0).getTime();
  it("names a synced and an offline phone with the time of the last batch", () => {
    const at = new Date(2026, 5, 15, 11, 30).getTime();
    expect(moneyStatusLine({ state: "synced", lastBatchMs: at }, now)).toMatch(
      /^Synced from the phone · Today · /,
    );
    expect(moneyStatusLine({ state: "offline", lastBatchMs: at }, now)).toMatch(
      /^Phone is offline, last synced Today · /,
    );
  });

  it("says what is wrong with a phone that cannot sync, and nothing for none", () => {
    expect(moneyStatusLine({ state: "tooOld", lastBatchMs: null }, now)).toContain("too old");
    expect(moneyStatusLine({ state: "noSources", lastBatchMs: null }, now)).toContain(
      "no Money sources",
    );
    expect(moneyStatusLine({ state: "waiting", lastBatchMs: null }, now)).toContain("Waiting");
    expect(moneyStatusLine({ state: "none", lastBatchMs: null }, now)).toBeNull();
  });

  it("counts the changes that wait for the phone, with the right plural", () => {
    expect(moneyPendingLine(0)).toBeNull();
    expect(moneyPendingLine(undefined)).toBeNull();
    expect(moneyPendingLine(1)).toBe("1 change waits for the phone");
    expect(moneyPendingLine(2)).toBe("2 changes wait for the phone");
    expect(moneyPendingLine(12)).toBe("12 changes wait for the phone");
  });

  it("asks for setup only when neither this PC nor the phone has a source and nothing is stored", () => {
    const on = { ...DEFAULT_NOTIFICATION_STORAGE, historyEnabled: true };
    expect(needsMoneySetup(on, 0, false)).toBe(true);
    expect(needsMoneySetup(on, 3, false)).toBe(false);
    expect(needsMoneySetup(on, 0, true)).toBe(false);
  });
});

describe("amounts typed by hand (SPEC-41)", () => {
  it("reads thousands in groups of three and one or two decimals, in minor units", () => {
    for (const [text, minor] of [
      ["32000", 3_200_000],
      ["32.000", 3_200_000],
      ["32,000", 3_200_000],
      ["32 000", 3_200_000],
      ["  32.000\u00a0", 3_200_000],
      ["1.234.567", 123_456_700],
      ["1.234,56", 123_456],
      ["1,234.56", 123_456],
      ["32.50", 3_250],
      ["32,5", 3_250],
      ["0,05", 5],
      ["1000000000000", 100_000_000_000_000],
    ] as const) {
      expect(parseAmount(text), text).toBe(minor);
    }
  });

  it("refuses what is empty, negative, zero, too large or unclear, and never guesses", () => {
    for (const text of [
      "",
      "   ",
      "0",
      "0,00",
      "-5",
      "+5",
      "Rp 32.000",
      "32.0000",
      "3.2000",
      "0.500",
      "1.000,000",
      "1.000.50",
      "1,000 000",
      "32 5",
      "32.",
      ".5",
      "1e3",
      "1000000000000,01",
    ]) {
      expect(parseAmount(text), JSON.stringify(text)).toBeNull();
    }
  });

  it("writes a stored amount back so that it reads as itself", () => {
    for (const minor of [5, 3_250, 3_200_000, 123_456]) {
      expect(parseAmount(amountText(minor))).toBe(minor);
    }
  });
});

describe("the amount field (the cases of MoneyModelsTest.kt)", () => {
  const cases = amountCases
    .split(/\r?\n/)
    .filter((line) => line && !line.startsWith("#"))
    .map((line) => line.split(" | "));
  const split = (marked: string) => ({
    text: marked.replace("^", ""),
    cursor: marked.indexOf("^"),
  });
  const marked = ({ text, cursor }: { text: string; cursor: number }) =>
    `${text.slice(0, cursor)}^${text.slice(cursor)}`;

  it("has cases of every kind", () => {
    expect(new Set(cases.map((c) => c[0]))).toEqual(new Set(["keys", "type", "forward", "leave"]));
  });

  it.each(cases)("%s %s | %s", (kind, first, second, third) => {
    if (kind === "leave") {
      expect(tidyAmount(first)).toBe(second);
      return;
    }
    if (kind === "keys") {
      let field = { text: "", cursor: 0 };
      for (const key of first) {
        const typed = field.text.slice(0, field.cursor) + key + field.text.slice(field.cursor);
        field = groupAmount(field.text, typed, field.cursor + 1);
      }
      expect(marked(field)).toBe(second);
      return;
    }
    const edit = split(second);
    expect(marked(groupAmount(split(first).text, edit.text, edit.cursor, kind === "forward"))).toBe(
      third,
    );
  });
});
