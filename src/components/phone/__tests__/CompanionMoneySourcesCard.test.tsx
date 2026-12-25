import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  MoneySourcesCopyReport,
  PhoneMoneySource,
  PhoneMoneySources,
} from "@/lib/tauri";
import { useAppStore } from "@/store/useAppStore";
import { DEFAULT_NOTIFICATION_STORAGE } from "@/lib/notificationStorage";

let view: PhoneMoneySources | null = null;
const load = vi.fn(async (_serial: string) => view);
const change = vi.fn(async (_serial: string, _pkg: string, _sources: PhoneMoneySource[]) => {});
const copy = vi.fn(
  async (_serial: string): Promise<MoneySourcesCopyReport> => ({
    copied: 0,
    missing: [],
    stopped: null,
  }),
);
let emit: (name: string) => void = () => {};

vi.mock("@/lib/tauri", () => ({
  phoneLinkMoneySources: (serial: string) => load(serial),
  phoneLinkSetMoneySources: (serial: string, pkg: string, sources: PhoneMoneySource[]) =>
    change(serial, pkg, sources),
  phoneLinkCopyMoneySources: (serial: string) => copy(serial),
}));

const handlers = new Map<string, () => void>();
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, handler: () => void) => {
    handlers.set(name, handler);
    return () => {};
  },
}));

import { CompanionMoneySourcesCard } from "../CompanionMoneySourcesCard";

const BANK = "com.example.bank";
const WALLET = "com.example.wallet";

const bank = (id = "bank_1", enabled = true): PhoneMoneySource => ({
  id,
  type: "bank",
  ruleTemplate: "generic_bank",
  enabled,
  label: "Everyday account",
});

const phoneView = (over: Partial<PhoneMoneySources> = {}): PhoneMoneySources => ({
  apps: [{ package: BANK, label: "Example Bank", sources: [bank()] }],
  phoneApps: [
    { package: BANK, label: "Example Bank" },
    { package: WALLET, label: "Example Wallet" },
  ],
  captureOn: true,
  canManage: true,
  connected: true,
  ...over,
});

const own = (pkg: string) => ({
  retention: "transactions" as const,
  retentionDays: 30 as const,
  sensitive: true,
  moneySources: [
    { id: "src_bank_1", type: "bank" as const, ruleTemplate: "generic_bank", enabled: true },
  ],
  pkg,
});

describe("CompanionMoneySourcesCard (SPEC-35 Phase 3)", () => {
  let container: HTMLDivElement;
  let root: Root;

  const text = () => container.textContent ?? "";
  const tick = () => act(async () => void (await Promise.resolve()));
  const button = (name: string) =>
    [...container.querySelectorAll("button")].find(
      (b) => (b.getAttribute("aria-label") ?? b.textContent?.trim()) === name,
    );
  const click = async (name: string) => {
    const b = button(name);
    if (!b) throw new Error(`no button "${name}" in: ${text()}`);
    await act(async () => b.click());
    await tick();
  };
  const pick = async (label: string, value: string) => {
    const el = container.querySelector<HTMLSelectElement>(`select[aria-label="${label}"]`)!;
    await act(async () => {
      const set = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")!.set!;
      set.call(el, value);
      el.dispatchEvent(new Event("change", { bubbles: true }));
    });
  };
  const typeName = async (value: string) => {
    const el = container.querySelector<HTMLInputElement>('input[aria-label="Name"]')!;
    await act(async () => {
      const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
      set.call(el, value);
      el.dispatchEvent(new Event("input", { bubbles: true }));
    });
  };
  const render = async () => {
    await act(async () => root.render(<CompanionMoneySourcesCard serial="companion-abc" />));
    await tick();
    await tick();
  };
  const withOwn = (...pkgs: string[]) =>
    useAppStore.setState({
      notificationStorage: {
        ...DEFAULT_NOTIFICATION_STORAGE,
        historyEnabled: true,
        perApp: Object.fromEntries(pkgs.map((p) => [p, own(p)])),
      },
    });

  beforeEach(() => {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    vi.clearAllMocks();
    handlers.clear();
    emit = (name) => handlers.get(name)?.();
    view = phoneView();
    useAppStore.setState({ notificationStorage: DEFAULT_NOTIFICATION_STORAGE });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
  });

  it("shows nothing for a phone that sent no Money settings", async () => {
    view = null;
    await render();
    expect(container.innerHTML).toBe("");
  });

  it("lists the phone's apps with their sources, read-only without the right", async () => {
    view = phoneView({ canManage: false });
    await render();
    expect(text()).toContain("Money sources");
    expect(text()).toContain("Managed on the phone");
    expect(text()).toContain("Example Bank");
    expect(text()).toContain("Everyday account");
    expect(container.querySelectorAll("[role=switch]")).toHaveLength(0);
    expect(button("Add a source")).toBeUndefined();
    expect(button("Copy from this PC")).toBeUndefined();
  });

  it("shows the last known sources read-only while the phone is offline", async () => {
    view = phoneView({ connected: false, canManage: false });
    await render();
    expect(text()).toContain("Phone is offline");
    expect(text()).toContain("Everyday account");
    expect(container.querySelectorAll("[role=switch]")).toHaveLength(0);
    expect(button("Add a source")).toBeUndefined();
  });

  it("turns a source off by sending the whole list of its app, and shows the phone's answer only", async () => {
    await render();
    const sw = container.querySelector<HTMLElement>("[role=switch]")!;
    expect(sw.getAttribute("aria-checked")).toBe("true");
    expect(sw.getAttribute("aria-label")).toBe("Read Everyday account in Example Bank");
    await act(async () => sw.click());
    await tick();
    expect(change).toHaveBeenCalledWith("companion-abc", BANK, [bank("bank_1", false)]);
    // Nothing is assumed: the switch changes when the phone sends its settings.
    expect(
      container.querySelector("[role=switch]")!.getAttribute("aria-checked"),
    ).toBe("true");
    view = phoneView({
      apps: [{ package: BANK, label: "Example Bank", sources: [bank("bank_1", false)] }],
    });
    await act(async () => emit("phone-link-money"));
    await tick();
    expect(
      container.querySelector("[role=switch]")!.getAttribute("aria-checked"),
    ).toBe("false");
  });

  it("adds a source to an app from the phone's list with a name of the user's choice", async () => {
    await render();
    await click("Add a source");
    await pick("App", WALLET);
    await pick("Type", "ewallet");
    await typeName("Spending wallet");
    await click("Add source");
    expect(change).toHaveBeenCalledWith("companion-abc", WALLET, [
      {
        id: "src_ewallet_1",
        type: "ewallet",
        ruleTemplate: "generic_ewallet",
        enabled: true,
        label: "Spending wallet",
      },
    ]);
  });

  it("adds a second source to an app that has one and keeps the first", async () => {
    await render();
    await click("Add a source");
    await pick("App", BANK);
    await pick("Type", "bank");
    await typeName("Savings");
    await click("Add source");
    const [, pkg, sources] = change.mock.calls[0];
    expect(pkg).toBe(BANK);
    expect(sources.map((s) => s.id)).toEqual(["bank_1", "src_bank_1"]);
    expect(sources[1].label).toBe("Savings");
  });

  it("says saved transactions stay before a source is removed, and removes only on confirm", async () => {
    await render();
    await click("Remove Everyday account from Example Bank");
    expect(text()).toContain("Saved transactions stay");
    expect(change).not.toHaveBeenCalled();
    await click("Cancel");
    expect(text()).not.toContain("Saved transactions stay");
    await click("Remove Everyday account from Example Bank");
    await click("Remove source");
    expect(change).toHaveBeenCalledWith("companion-abc", BANK, []);
  });

  it("says what went wrong in the phone's own words", async () => {
    change.mockRejectedValueOnce("This app is no longer on the phone");
    await render();
    await act(async () => container.querySelector<HTMLElement>("[role=switch]")!.click());
    await tick();
    const alert = container.querySelector('[role="alert"]');
    expect(alert?.textContent).toBe("This app is no longer on the phone");
  });

  it("copies this PC's sources when the phone has none, says how many, and names the missing apps", async () => {
    view = phoneView({ apps: [] });
    withOwn(BANK, WALLET, "com.example.old");
    copy.mockResolvedValueOnce({ copied: 2, missing: ["com.example.old"], stopped: null });
    await render();
    expect(text()).toContain("Copy from this PC");
    await click("Copy from this PC");
    expect(copy).toHaveBeenCalledWith("companion-abc");
    const status = container.querySelector('[role="status"]')!.textContent!;
    expect(status).toContain("Copied the sources of 2 apps");
    expect(status).toContain("com.example.old");
    expect(status).toContain("Not on the phone");
  });

  it("says when a copy stopped halfway and offers to add the rest", async () => {
    view = phoneView({ apps: [] });
    withOwn(BANK, WALLET);
    copy.mockResolvedValueOnce({
      copied: 1,
      missing: [],
      stopped: "The phone did not answer",
    });
    await render();
    await click("Copy from this PC");
    const status = container.querySelector('[role="status"]')!.textContent!;
    expect(status).toContain("Copied the sources of 1 app");
    expect(status).toContain("Stopped: The phone did not answer");
    // The phone now has one of them: the rest is offered as the way to carry on.
    view = phoneView({ apps: [{ package: BANK, label: "Example Bank", sources: [bank()] }] });
    await act(async () => emit("phone-link-money"));
    await tick();
    expect(button("Add these apps to the phone")).toBeDefined();
  });

  it("offers no copy without the right, to a phone that has sources, or from a PC that has none", async () => {
    view = phoneView({ apps: [], canManage: false });
    withOwn(BANK);
    await render();
    expect(button("Copy from this PC")).toBeUndefined();
    expect(text()).toContain("May manage settings");

    view = phoneView({ apps: [{ package: BANK, label: "Example Bank", sources: [bank()] }] });
    withOwn(BANK);
    await act(async () => emit("phone-link-money"));
    await tick();
    expect(button("Copy from this PC")).toBeUndefined();

    view = phoneView({ apps: [] });
    useAppStore.setState({ notificationStorage: DEFAULT_NOTIFICATION_STORAGE });
    await act(async () => emit("phone-link-money"));
    await tick();
    expect(button("Copy from this PC")).toBeUndefined();
  });

  describe("switching to another phone while a request runs", () => {
    const renderFor = async (serial: string) => {
      await act(async () => root.render(<CompanionMoneySourcesCard serial={serial} />));
      await tick();
      await tick();
    };
    const switchEnabled = () =>
      !container.querySelector<HTMLButtonElement>("[role=switch]")!.disabled;

    it("leaves the new phone's controls usable", async () => {
      change.mockImplementationOnce(() => new Promise<void>(() => {}));
      await render();
      await act(async () => container.querySelector<HTMLElement>("[role=switch]")!.click());
      await tick();
      expect(switchEnabled()).toBe(false);
      await renderFor("companion-other");
      expect(switchEnabled()).toBe(true);
    });

    it("lets an old request that ends later leave the new phone's request alone", async () => {
      let endOld: () => void = () => {};
      change.mockImplementationOnce(() => new Promise<void>((r) => (endOld = r)));
      change.mockImplementationOnce(() => new Promise<void>(() => {}));
      await render();
      await act(async () => container.querySelector<HTMLElement>("[role=switch]")!.click());
      await tick();
      await renderFor("companion-other");
      await act(async () => container.querySelector<HTMLElement>("[role=switch]")!.click());
      await tick();
      expect(switchEnabled()).toBe(false);
      await act(async () => endOld());
      await tick();
      expect(switchEnabled()).toBe(false);
    });
  });

  describe("a second change before the phone's new settings arrive", () => {
    const twoSources = () =>
      phoneView({
        apps: [
          { package: BANK, label: "Example Bank", sources: [bank("bank_1"), bank("bank_2")] },
        ],
      });
    const flip = async (i: number) => {
      await act(async () => container.querySelectorAll<HTMLElement>("[role=switch]")[i].click());
      await tick();
    };

    it("builds on the first change, not on the old list", async () => {
      view = twoSources();
      await render();
      await flip(0);
      await flip(1);
      expect(change).toHaveBeenCalledTimes(2);
      const second = change.mock.calls[1][2];
      expect(second.map((s) => [s.id, s.enabled])).toEqual([
        ["bank_1", false],
        ["bank_2", false],
      ]);
    });

    it("goes back to what the phone announces, and stays usable when it announces nothing", async () => {
      view = twoSources();
      await render();
      await flip(0);
      // The phone saved something else than asked, and says so.
      view = phoneView({
        apps: [
          { package: BANK, label: "Example Bank", sources: [bank("bank_1"), bank("bank_2", false)] },
        ],
      });
      await act(async () => emit("phone-link-money"));
      await tick();
      await flip(0);
      expect(change.mock.calls[1][2].map((s) => [s.id, s.enabled])).toEqual([
        ["bank_1", false],
        ["bank_2", false],
      ]);
      const sw = container.querySelectorAll<HTMLButtonElement>("[role=switch]")[1];
      expect(sw.disabled).toBe(false);
    });
  });

  it("explains a mixed setup and offers only the apps the phone does not read", async () => {
    // The phone reads the bank; this PC also has the wallet.
    withOwn(BANK, WALLET);
    await render();
    expect(text()).toContain("This PC still reads 1 app that the phone does not");
    expect(text()).toContain("cannot be matched");
    await click("Add these apps to the phone");
    expect(copy).toHaveBeenCalledTimes(1);
  });

  it("says nothing about a mixed setup when the phone reads everything this PC does", async () => {
    withOwn(BANK);
    await render();
    expect(text()).not.toContain("still reads");
    expect(button("Add these apps to the phone")).toBeUndefined();
  });

  it("does not offer the mixed-setup copy without the right", async () => {
    view = phoneView({ canManage: false });
    withOwn(BANK, WALLET);
    await render();
    expect(text()).toContain("This PC still reads 1 app that the phone does not");
    expect(button("Add these apps to the phone")).toBeUndefined();
  });
});
