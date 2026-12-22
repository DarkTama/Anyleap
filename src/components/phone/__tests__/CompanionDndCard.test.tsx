import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CompanionDnd } from "@/lib/tauri";

let dnd: CompanionDnd | null = null;
const load = vi.fn(async (_serial: string) => dnd);
const change = vi.fn(
  async (_serial: string, _on: boolean): Promise<"done" | "asked_on_phone"> => "done",
);
const handlers: Record<string, () => void> = {};

vi.mock("@/lib/tauri", () => ({
  phoneLinkDnd: (serial: string) => load(serial),
  phoneLinkSetDnd: (serial: string, on: boolean) => change(serial, on),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, handler: () => void) => {
    handlers[name] = handler;
    return () => {};
  },
}));

import { CompanionDndCard } from "../CompanionDndCard";

const ASKED = "Android only lets you turn this off on the phone. We sent it a notification that opens the setting.";
const NO_ACCESS = "Allow notification access in AnyLeap on the phone first.";

describe("CompanionDndCard (SPEC-35 Phase 2b)", () => {
  let container: HTMLDivElement;
  let root: Root;
  const shown = vi.fn<(shown: boolean) => void>();

  const text = () => container.textContent ?? "";
  const tick = () => act(async () => void (await Promise.resolve()));
  const sw = () => container.querySelector<HTMLButtonElement>("[role=switch]");
  const render = async (serial = "companion-abc") => {
    await act(async () =>
      root.render(<CompanionDndCard serial={serial} onShownChange={shown} />),
    );
    await tick();
    await tick();
  };
  const toggle = async () => {
    await act(async () => sw()!.click());
    await tick();
  };
  const emit = async (name: string) => {
    await act(async () => handlers[name]());
    await tick();
  };

  beforeEach(() => {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    vi.clearAllMocks();
    dnd = { on: false, canSet: true, connected: true };
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    vi.useRealTimers();
    await act(async () => root.unmount());
    container.remove();
  });

  it("draws nothing when the phone has told us nothing", async () => {
    dnd = null;
    await render();
    expect(load).toHaveBeenCalledWith("companion-abc");
    expect(container.innerHTML).toBe("");
    expect(shown).toHaveBeenLastCalledWith(false);
  });

  it("shows the reported state and only that", async () => {
    await render();
    expect(text()).toContain("Do Not Disturb");
    expect(text()).toContain("Off");
    expect(sw()!.getAttribute("aria-label")).toBe("Do Not Disturb");
    expect(sw()!.getAttribute("aria-checked")).toBe("false");
    expect(sw()!.disabled).toBe(false);

    dnd = { on: true, canSet: true, connected: true };
    await emit("phone-link-dnd");
    expect(text()).toContain("On");
    expect(sw()!.getAttribute("aria-checked")).toBe("true");
  });

  it("says the phone is offline and disables the switch, keeping the last state", async () => {
    dnd = { on: true, canSet: true, connected: false };
    await render();
    expect(text()).toContain("Phone is offline");
    expect(sw()!.disabled).toBe(true);
    expect(sw()!.getAttribute("aria-checked")).toBe("true");
    expect(shown).toHaveBeenLastCalledWith(false);
  });

  it("asks for notification access when the phone cannot set it", async () => {
    dnd = { on: false, canSet: false, connected: true };
    await render();
    expect(text()).toContain(NO_ACCESS);
    expect(sw()!.disabled).toBe(true);
  });

  it("reports itself shown only while the phone is connected", async () => {
    await render();
    expect(shown).toHaveBeenLastCalledWith(true);
    dnd = { on: false, canSet: true, connected: false };
    await emit("phone-link-status");
    expect(shown).toHaveBeenLastCalledWith(false);
  });

  it("does not count as shown while the phone cannot set it", async () => {
    dnd = { on: false, canSet: false, connected: true };
    await render();
    expect(shown).toHaveBeenLastCalledWith(false);
    expect(shown).not.toHaveBeenCalledWith(true);
  });

  it("sends the request for the opposite of the reported state and waits for the phone", async () => {
    await render();
    await toggle();
    expect(change).toHaveBeenCalledWith("companion-abc", true);
    // Nothing is assumed: still the reported state until the phone says otherwise.
    expect(sw()!.getAttribute("aria-checked")).toBe("false");
  });

  it("disables the switch while a request is running", async () => {
    let finish: (v: "done") => void = () => {};
    change.mockImplementationOnce(() => new Promise((r) => (finish = r)));
    await render();
    await toggle();
    expect(sw()!.disabled).toBe(true);
    await act(async () => finish("done"));
    await tick();
    expect(sw()!.disabled).toBe(false);
  });

  it("shows the answer when turning on failed", async () => {
    change.mockRejectedValueOnce("The phone did not turn Do Not Disturb on. Check its Do Not Disturb settings.");
    await render();
    await toggle();
    expect(container.querySelector("[role=alert]")?.textContent).toContain(
      "The phone did not turn Do Not Disturb on.",
    );
  });

  it("tells the user where to turn it off when only the phone can", async () => {
    dnd = { on: true, canSet: true, connected: true };
    change.mockResolvedValueOnce("asked_on_phone");
    await render();
    await toggle();
    expect(text()).toContain(ASKED);
  });

  it("drops the asked line once the phone reports it off", async () => {
    dnd = { on: true, canSet: true, connected: true };
    change.mockResolvedValueOnce("asked_on_phone");
    await render();
    await toggle();
    expect(text()).toContain(ASKED);

    dnd = { on: false, canSet: true, connected: true };
    await emit("phone-link-dnd");
    expect(text()).not.toContain(ASKED);
  });

  it("keeps the asked line while the phone still reports it on", async () => {
    dnd = { on: true, canSet: true, connected: true };
    change.mockResolvedValueOnce("asked_on_phone");
    await render();
    await toggle();
    await emit("phone-link-dnd");
    expect(text()).toContain(ASKED);
  });

  it("drops the asked line after 60 seconds", async () => {
    vi.useFakeTimers();
    dnd = { on: true, canSet: true, connected: true };
    change.mockResolvedValueOnce("asked_on_phone");
    await render();
    await toggle();
    expect(text()).toContain(ASKED);
    await act(async () => void vi.advanceTimersByTime(59_000));
    expect(text()).toContain(ASKED);
    await act(async () => void vi.advanceTimersByTime(1_500));
    expect(text()).not.toContain(ASKED);
  });

  it("ignores a late answer after switching to another phone", async () => {
    let fail: (e: string) => void = () => {};
    change.mockImplementationOnce(() => new Promise((_, r) => (fail = r)));
    await render("companion-abc");
    await toggle();
    await render("companion-other");
    await act(async () => fail("The phone did not answer"));
    await tick();
    expect(container.querySelector("[role=alert]")).toBeNull();
    expect(sw()!.disabled).toBe(false);
  });

  it("ignores a late state for the phone that was shown before", async () => {
    let first: (v: CompanionDnd | null) => void = () => {};
    load.mockImplementationOnce(() => new Promise((r) => (first = r)));
    await render("companion-abc");
    dnd = { on: true, canSet: true, connected: true };
    await render("companion-other");
    await act(async () => first({ on: false, canSet: true, connected: true }));
    await tick();
    expect(sw()!.getAttribute("aria-checked")).toBe("true");
  });

  it("reloads on the status and link events too", async () => {
    await render();
    load.mockClear();
    await emit("phone-link-status");
    await emit("phone-link-changed");
    expect(load).toHaveBeenCalledTimes(2);
  });
});
