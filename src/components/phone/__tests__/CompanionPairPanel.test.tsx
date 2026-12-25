import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PhoneLinkPhone } from "@/lib/tauri";

const NOW = new Date("2026-12-05T10:00:00Z").getTime();

const start = vi.fn(async () => ({
  pin: "481306",
  qrUri: "anyleap-phone://pair?v=1",
  shortCode: "0123-4567-89AB-CDEF-0123",
  expiresAtMs: Date.now() + 120_000,
}));
const cancel = vi.fn(async () => {});
const unpair = vi.fn(async (_id: string) => {});
const currentPin = vi.fn(async (): Promise<string | null> => null);
let phones: PhoneLinkPhone[] = [];
let emit: (p: { deviceId: string; name: string; connected: boolean }) => void = () => {};

vi.mock("@/lib/tauri", () => ({
  phoneLinkStartPairing: () => start(),
  phoneLinkCancelPairing: () => cancel(),
  phoneLinkListPhones: async () => phones,
  phoneLinkUnpair: (id: string) => unpair(id),
  phoneLinkCurrentPin: () => currentPin(),
  phoneLinkInstallState: async () => ({ state: "missing", bundled: "1.3.0" }),
  phoneLinkInstallCompanion: () => new Promise(() => {}),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: async (_name: string, handler: (e: { payload: unknown }) => void) => {
    emit = (payload) => handler({ payload });
    return () => {};
  },
}));

import { useAppStore } from "@/store/useAppStore";
import { CompanionPairPanel } from "../CompanionPairPanel";

describe("CompanionPairPanel (SPEC-35)", () => {
  let container: HTMLDivElement;
  let root: Root;
  const onClose = vi.fn();

  const tick = (ms = 0) => act(async () => void (await vi.advanceTimersByTimeAsync(ms)));
  const text = () => container.textContent ?? "";
  const click = async (label: string) => {
    const button = [...container.querySelectorAll("button")].find(
      (b) => (b.getAttribute("aria-label") ?? b.textContent?.trim()) === label,
    );
    if (!button) throw new Error(`no button "${label}" in: ${text()}`);
    await act(async () => button.click());
    await tick();
  };
  const render = async () => {
    await act(async () => root.render(<CompanionPairPanel onClose={onClose} />));
    await tick(10);
  };

  beforeEach(() => {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    vi.useFakeTimers({ now: NOW });
    vi.clearAllMocks();
    currentPin.mockResolvedValue(null);
    phones = [];
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
    vi.useRealTimers();
  });

  it("shows the QR code, PIN, short code and countdown", async () => {
    await render();
    expect(start).toHaveBeenCalledTimes(1);
    expect(container.querySelector("svg[aria-label='Pairing QR code']")).not.toBeNull();
    expect(text()).toContain("481 306");
    expect(text()).toContain("Check the phone shows 0123-4567-89AB-CDEF-0123");
    const groups = [...container.querySelectorAll("b > span.whitespace-nowrap")];
    expect(groups.map((g) => g.textContent)).toEqual(["0123-", "4567-", "89AB-", "CDEF-", "0123"]);
    expect(text()).toContain("One phone per code");
    await tick(6_000);
    expect(text()).toContain("Expires in 1:54");
  });

  it("lists a phone ready over adb above the code, and an install does not disturb the pairing", async () => {
    useAppStore.setState({
      devices: [
        { serial: "R58M", state: "device", model: "Pixel", product: null },
        { serial: "companion-abc", state: "companion", model: "Pixel", product: null },
      ],
    });
    try {
      await render();
      expect(text()).toContain("AnyLeap Companion is not on Pixel");
      expect(container.querySelectorAll("[aria-label='AnyLeap Companion install']").length).toBe(1);
      await click("Install on phone");
      expect(text()).toContain("Installing AnyLeap Companion…");
      // The window stays open: same code, no second start, no cancel.
      expect(text()).toContain("481 306");
      expect(container.querySelector("svg[aria-label='Pairing QR code']")).not.toBeNull();
      expect(start).toHaveBeenCalledTimes(1);
      expect(cancel).not.toHaveBeenCalled();
    } finally {
      useAppStore.setState({ devices: [] });
    }
  });

  it("expires the code and New code starts again", async () => {
    await render();
    await tick(121_000);
    expect(text()).toContain("Code expired");
    expect(text()).not.toContain("481 306");
    await click("New code");
    await tick(10);
    expect(start).toHaveBeenCalledTimes(2);
    expect(text()).toContain("481 306");
  });

  it("shows the PIN the desktop rotated after a lockout", async () => {
    await render();
    currentPin.mockResolvedValue("112233");
    await tick(1_000);
    expect(text()).toContain("112 233");
  });

  it("Cancel voids the code once", async () => {
    await render();
    await click("Cancel");
    expect(onClose).toHaveBeenCalled();
    await act(async () => root.unmount());
    expect(cancel).toHaveBeenCalledTimes(1);
    root = createRoot(container);
  });

  it("closing the dialog also voids the code", async () => {
    await render();
    await act(async () => root.unmount());
    expect(cancel).toHaveBeenCalledTimes(1);
    root = createRoot(container);
  });

  it("reports a newly paired phone and closes after 2 s", async () => {
    phones = [{ deviceId: "old", name: "Old phone", connected: false }];
    await render();
    await act(async () => emit({ deviceId: "old", name: "Old phone", connected: true }));
    await tick();
    expect(text()).not.toContain("Paired with");
    await act(async () => emit({ deviceId: "new", name: "Tama's phone", connected: true }));
    await tick();
    expect(text()).toContain("Paired with Tama's phone");
    expect(onClose).not.toHaveBeenCalled();
    await tick(2_000);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("removes a paired phone only after a confirm", async () => {
    phones = [{ deviceId: "abc", name: "Tama's phone", connected: true }];
    await render();
    expect(text()).toContain("Connected");
    await click("Remove Tama's phone");
    expect(unpair).not.toHaveBeenCalled();
    await click("Keep");
    await click("Remove Tama's phone");
    phones = [];
    await click("Remove");
    expect(unpair).toHaveBeenCalledWith("abc");
    expect(text()).not.toContain("Tama's phone");
  });

  it("shows why pairing could not start and retries", async () => {
    start.mockRejectedValueOnce("Port 4181 is in use");
    await render();
    expect(text()).toContain("Port 4181 is in use");
    await click("Try again");
    await tick(10);
    expect(text()).toContain("481 306");
  });
});
