import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CompanionSettings } from "@/lib/tauri";
import { useAppStore } from "@/store/useAppStore";
import { DEFAULT_NOTIFICATION_STORAGE } from "@/lib/notificationStorage";

let settings: CompanionSettings | null = null;
const load = vi.fn(async (_serial: string) => settings);
const change = vi.fn(async (_serial: string, _pkg: string, _forwarded: boolean) => {});
let emitSettings: () => void = () => {};
let emitStatus: () => void = () => {};

vi.mock("@/lib/tauri", () => ({
  phoneLinkSettings: (serial: string) => load(serial),
  phoneLinkSetForwarding: (serial: string, pkg: string, forwarded: boolean) =>
    change(serial, pkg, forwarded),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, handler: () => void) => {
    if (name === "phone-link-settings") emitSettings = handler;
    if (name === "phone-link-status") emitStatus = handler;
    return () => {};
  },
}));

import { CompanionSettingsCard } from "../CompanionSettingsCard";

const app = (pkg: string, forwarded: boolean) => ({
  package: pkg,
  label: `App ${pkg.split(".").pop()}`,
  forwarded,
});

const source = (enabled: boolean) => ({
  id: "s1",
  type: "bank" as const,
  ruleTemplate: "generic",
  enabled,
});

describe("CompanionSettingsCard (SPEC-35 Phase 2b)", () => {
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
  const render = async () => {
    await act(async () => root.render(<CompanionSettingsCard serial="companion-abc" />));
    await tick();
    await tick();
  };
  const switches = () => [...container.querySelectorAll("[role=switch]")];

  beforeEach(() => {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    vi.clearAllMocks();
    settings = {
      apps: [app("com.example.mail", true), app("com.example.game", false)],
      canManage: false,
      connected: true,
    };
    useAppStore.setState({ notificationStorage: DEFAULT_NOTIFICATION_STORAGE });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
  });

  it("draws nothing when the command returns null", async () => {
    settings = null;
    await render();
    expect(load).toHaveBeenCalledWith("companion-abc");
    expect(container.innerHTML).toBe("");
  });

  it("is read-only text, without switches, when the PC may not manage", async () => {
    await render();
    expect(text()).toContain("Companion settings");
    expect(text()).toContain("Managed on the phone");
    expect(text()).toContain("Notifications sent to PCs");
    expect(text()).toContain("All apps except 1");
    expect(button("View apps")).toBeDefined();
    await click("View apps");
    expect(switches()).toHaveLength(0);
    expect(text()).toContain("Sent to PCs");
    expect(text()).toContain("Stays on phone");
    expect(button("Hide apps")).toBeDefined();
  });

  it("says All apps when every app is sent", async () => {
    settings = { ...settings!, apps: [app("com.example.mail", true)] };
    await render();
    expect(text()).toContain("All apps");
    expect(text()).not.toContain("All apps except");
  });

  it("has switches that call the command with serial, package and value", async () => {
    settings = { ...settings!, canManage: true };
    await render();
    expect(text()).toContain("Changes apply on the phone, for all PCs.");
    expect(button("Change")).toBeDefined();
    await click("Change");
    expect(switches()).toHaveLength(2);
    await click("Send App game to PCs");
    expect(change).toHaveBeenCalledWith("companion-abc", "com.example.game", true);
    await click("Send App mail to PCs");
    expect(change).toHaveBeenCalledWith("companion-abc", "com.example.mail", false);
  });

  it("disables a switch while its request runs", async () => {
    settings = { ...settings!, canManage: true };
    let done: () => void = () => {};
    change.mockImplementationOnce(() => new Promise<void>((resolve) => (done = resolve)));
    await render();
    await click("Change");
    await click("Send App game to PCs");
    expect(button("Send App game to PCs")?.hasAttribute("disabled")).toBe(true);
    await act(async () => done());
    await tick();
    expect(button("Send App game to PCs")?.hasAttribute("disabled")).toBe(false);
  });

  it("shows a rejection as an alert, and the list stays as it was", async () => {
    settings = { ...settings!, canManage: true };
    change.mockRejectedValueOnce("Turn on May manage settings for this PC on the phone first");
    await render();
    await click("Change");
    await click("Send App game to PCs");
    expect(container.querySelector("[role=alert]")?.textContent).toContain(
      "Turn on May manage settings for this PC on the phone first",
    );
    expect(button("Send App game to PCs")?.getAttribute("aria-checked")).toBe("false");
  });

  it("is read-only and says so while the phone is offline", async () => {
    settings = { ...settings!, canManage: true, connected: false };
    await render();
    expect(text()).toContain("Phone is offline. Showing the last known settings.");
    expect(button("View apps")).toBeDefined();
    await click("View apps");
    expect(switches()).toHaveLength(0);
  });

  it("reloads on a settings event and on a link status change", async () => {
    await render();
    const calls = load.mock.calls.length;
    settings = { ...settings!, apps: [app("com.example.mail", true)] };
    await act(async () => emitSettings());
    await tick();
    expect(load.mock.calls.length).toBe(calls + 1);
    expect(text()).toContain("All apps");
    expect(text()).not.toContain("All apps except");
    await act(async () => emitStatus());
    await tick();
    expect(load.mock.calls.length).toBe(calls + 2);
  });

  it("warns about Money only for an app that is off with an enabled source", async () => {
    useAppStore.setState({
      notificationStorage: {
        ...DEFAULT_NOTIFICATION_STORAGE,
        perApp: {
          "com.example.bank": {
            retention: "transactions",
            retentionDays: 30,
            sensitive: false,
            moneySources: [source(true)],
          },
          "com.example.shop": {
            retention: "transactions",
            retentionDays: 30,
            sensitive: false,
            moneySources: [source(false)],
          },
          "com.example.paused": {
            retention: "none",
            retentionDays: 30,
            sensitive: false,
            moneySources: [source(true)],
          },
          "com.example.pay": {
            retention: "transactions",
            retentionDays: 30,
            sensitive: false,
            moneySources: [source(true)],
          },
        },
      },
    });
    settings = {
      ...settings!,
      apps: [
        app("com.example.bank", false),
        app("com.example.shop", false),
        app("com.example.pay", true),
        app("com.example.paused", false),
        app("com.example.game", false),
      ],
    };
    await render();
    await click("View apps");
    const line = "Money does not record new transactions from this app while it is off.";
    expect(text().split(line).length - 1).toBe(1);
    const rows = [...container.querySelectorAll("li")];
    const bank = rows.find((r) => r.textContent?.includes("App bank"));
    expect(bank?.textContent).toContain(line);
  });

  it("ignores a late answer for the phone that was shown before", async () => {
    let answerA: (s: CompanionSettings | null) => void = () => {};
    const forA = new Promise<CompanionSettings | null>((resolve) => (answerA = resolve));
    const listB = { apps: [app("com.example.mail", true)], canManage: false, connected: true };
    load.mockImplementationOnce(() => forA).mockImplementationOnce(async () => listB);
    await act(async () => root.render(<CompanionSettingsCard serial="companion-a" />));
    await act(async () => root.render(<CompanionSettingsCard serial="companion-b" />));
    await tick();
    expect(text()).toContain("All apps");
    await act(async () =>
      answerA({ apps: [app("com.example.game", false)], canManage: true, connected: true }),
    );
    await tick();
    expect(text()).not.toContain("All apps except");
    expect(button("Change")).toBeUndefined();
  });

  it("ignores an older reload that answers after a newer one", async () => {
    let first: (s: CompanionSettings | null) => void = () => {};
    const slow = new Promise<CompanionSettings | null>((resolve) => (first = resolve));
    load.mockImplementationOnce(() => slow);
    await render();
    settings = { ...settings!, apps: [app("com.example.mail", true)] };
    await act(async () => emitSettings());
    await tick();
    await act(async () => first({ ...settings!, apps: [app("com.example.game", false)] }));
    await tick();
    expect(text()).not.toContain("All apps except");
  });

  it("drops the error of a change made for the phone shown before", async () => {
    settings = { ...settings!, canManage: true };
    let fail: (e: string) => void = () => {};
    change.mockImplementationOnce(() => new Promise<void>((_, reject) => (fail = reject)));
    await act(async () => root.render(<CompanionSettingsCard serial="companion-a" />));
    await tick();
    await click("Change");
    await click("Send App game to PCs");
    await act(async () => root.render(<CompanionSettingsCard serial="companion-b" />));
    await tick();
    await act(async () => fail("Turn on May manage settings for this PC on the phone first"));
    await tick();
    expect(container.querySelector("[role=alert]")).toBeNull();
  });

  it("offers a search box only with more than 8 apps", async () => {
    await render();
    await click("View apps");
    expect(container.querySelector("input[type=search]")).toBeNull();
    settings = {
      ...settings!,
      apps: Array.from({ length: 9 }, (_, i) => app(`com.example.a${i}`, true)),
    };
    await act(async () => emitSettings());
    await tick();
    const search = container.querySelector<HTMLInputElement>("input[type=search]");
    expect(search?.getAttribute("aria-label")).toBe("Search apps");
    await act(async () => {
      const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
      set.call(search, "a3");
      search!.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(container.querySelectorAll("li")).toHaveLength(1);
    await act(async () => {
      const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
      set.call(search, "zzz");
      search!.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(text()).toContain("No app matches.");
  });
});
