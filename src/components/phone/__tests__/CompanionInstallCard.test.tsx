import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { InstallState } from "@/lib/tauri";
import type { CompanionInfo } from "@/lib/types";
import { useAppStore } from "@/store/useAppStore";

let state: InstallState = { state: "missing", bundled: "1.3.0" };
const read = vi.fn(async (_serial: string): Promise<InstallState> => state);
let finish: (s: InstallState) => void = () => {};
let fail: (e: string) => void = () => {};
const install = vi.fn(
  (_serial: string) =>
    new Promise<InstallState>((resolve, reject) => {
      finish = resolve;
      fail = reject;
    }),
);
const handlers: Record<string, () => void> = {};

vi.mock("@/lib/tauri", () => ({
  phoneLinkInstallState: (serial: string) => read(serial),
  phoneLinkInstallCompanion: (serial: string) => install(serial),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, handler: () => void) => {
    handlers[name] = handler;
    return () => {};
  },
}));

import { CompanionInstallCard } from "../CompanionInstallCard";

describe("CompanionInstallCard (SPEC-35 Phase 5a, mockup)", () => {
  let container: HTMLDivElement;
  let root: Root;
  const onPair = vi.fn();

  const text = () => container.textContent ?? "";
  const tick = () => act(async () => void (await Promise.resolve()));
  const button = (label: string) =>
    [...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === label);
  const render = async (
    serial = "R58M",
    props: { inPairing?: boolean; withPair?: boolean } = {},
  ) => {
    await act(async () =>
      root.render(
        <CompanionInstallCard
          serial={serial}
          deviceName="Pixel"
          onPair={props.withPair === false ? undefined : onPair}
          inPairing={props.inPairing}
        />,
      ),
    );
    await tick();
    await tick();
  };
  const click = async (label: string) => {
    await act(async () => button(label)!.click());
    await tick();
  };

  beforeEach(() => {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    vi.clearAllMocks();
    state = { state: "missing", bundled: "1.3.0" };
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    vi.useRealTimers();
    await act(async () => root.unmount());
    container.remove();
  });

  it("shows nothing for a build without the app", async () => {
    state = { state: "noPackage" };
    await render();
    expect(container.innerHTML).toBe("");
  });

  it("says the app is up to date, with and without adb, with no button", async () => {
    for (const [i, s] of (
      [
        { state: "current", installed: "1.4.0" },
        { state: "newer", installed: "1.4.0", bundled: "1.3.0" },
      ] as InstallState[]
    ).entries()) {
      for (const serial of [`R58M${i}`, `companion-${i}`]) {
        state = s;
        await render(serial);
        expect(text(), serial).toContain("Companion is up to date");
        expect(text(), serial).toContain("Version 1.4.0");
        expect(container.querySelector("button")).toBeNull();
      }
    }
  });

  it("tells a phone without adb that it is outdated, with no button", async () => {
    state = { state: "outdated", installed: "1.3.0", bundled: "1.4.0" };
    await render("companion-abc");
    expect(text()).toContain("Update AnyLeap Companion");
    expect(text()).toContain(
      "The phone has 1.3.0, this PC brings 1.4.0. Turn on Wireless debugging on the phone to update from here.",
    );
    expect(container.querySelector("button")).toBeNull();
    // adb appears for the phone: its entry changes to the adb serial.
    await render("R58M");
    expect(button("Update")).toBeDefined();
    expect(text()).not.toContain("Turn on Wireless debugging");
  });

  it("says what to do when USB may not control an outdated phone", async () => {
    state = { state: "outdated", installed: "1.3.0", bundled: "1.4.0" };
    useAppStore.setState({
      devices: [
        {
          serial: "USB1",
          state: "unauthorized",
          model: null,
          product: null,
          companion: { connected: true } as CompanionInfo,
        },
      ],
    });
    await render("USB1");
    expect(text()).toContain(
      "Allow USB debugging on the phone, or turn on Wireless debugging, to update from here.",
    );
    expect(container.querySelector("button")).toBeNull();
    useAppStore.setState({ devices: [] });
  });

  it("shows nothing for a phone without adb in any other state, or with no version", async () => {
    for (const s of [
      { state: "noPackage" },
      { state: "missing", bundled: "1.3.0" },
      { state: "unsupported", why: "abi" },
    ] as InstallState[]) {
      state = s;
      // A new serial each time, so the state is read again.
      await render(`companion-${s.state}`);
      expect(container.innerHTML, s.state).toBe("");
    }
    read.mockRejectedValue("failed");
    await render("companion-other");
    expect(container.innerHTML).toBe("");
    read.mockImplementation(async () => state);
  });

  it("reads again when a phone without adb reconnects with a newer version", async () => {
    state = { state: "outdated", installed: "1.3.0", bundled: "1.4.0" };
    await render("companion-abc");
    state = { state: "current", installed: "1.4.0" };
    await act(async () => handlers["phone-link-status"]());
    await tick();
    expect(text()).toContain("Companion is up to date");
  });

  it("offers Install when the app is missing, naming the phone", async () => {
    await render();
    expect(text()).toContain("AnyLeap Companion is not on Pixel");
    expect(text()).toContain("Notifications, messages, money, gallery and sharing without debugging.");
    expect(button("Install on phone")).toBeDefined();
  });

  it("offers Update with both versions and the promise about data", async () => {
    state = { state: "outdated", installed: "1.3.0", bundled: "1.4.0" };
    await render();
    expect(text()).toContain("The phone has 1.3.0, this PC brings 1.4.0. Your data on the phone stays.");
    expect(button("Update")).toBeDefined();
  });

  it("says why an unsupported phone has no button, and is silent about it while pairing", async () => {
    state = { state: "unsupported", why: "abi" };
    await render();
    expect(text()).toContain("This phone cannot run the Companion");
    expect(text()).toContain("Android 10 or newer and a 64-bit ARM processor");
    expect(container.querySelector("button")).toBeNull();
    await render("R58M", { inPairing: true });
    expect(container.innerHTML).toBe("");
  });

  it("turns the button off and says to check the phone while it installs; a second click does nothing", async () => {
    await render();
    await click("Install on phone");
    expect(text()).toContain("Installing AnyLeap Companion…");
    expect(text()).toContain("Check the phone if it asks for permission.");
    const busy = button("Installing…") as HTMLButtonElement;
    expect(busy.disabled).toBe(true);
    await act(async () => busy.click());
    await act(async () => busy.click());
    expect(install).toHaveBeenCalledTimes(1);
  });

  it("after a first install says to allow notifications and offers to pair", async () => {
    await render();
    await click("Install on phone");
    await act(async () => finish({ state: "current", installed: "1.3.0" }));
    await tick();
    expect(text()).toContain("Installed");
    expect(text()).toContain("Allow notifications on the phone, then pair it.");
    await click("Pair this phone");
    expect(onPair).toHaveBeenCalledTimes(1);
  });

  it("in the pairing panel the installed line stays but has no second pair button", async () => {
    await render("R58M", { inPairing: true, withPair: false });
    await click("Install on phone");
    await act(async () => finish({ state: "current", installed: "1.3.0" }));
    await tick();
    expect(text()).toContain("Allow notifications on the phone, then pair it.");
    expect(button("Pair this phone")).toBeUndefined();
  });

  it("after an update it says the app is up to date", async () => {
    state = { state: "outdated", installed: "1.3.0", bundled: "1.4.0" };
    await render();
    await click("Update");
    await act(async () => finish({ state: "current", installed: "1.4.0" }));
    await tick();
    expect(text()).toContain("Companion is up to date");
  });

  const UNCHANGED = "The version on the phone was not changed.";

  it.each([
    ["storage", "The phone is out of space", true, UNCHANGED],
    ["refused", "The phone did not allow it", true, UNCHANGED],
    ["timeout", "The phone did not answer", true, "Check the phone, then look again."],
    ["disconnected", "The phone disconnected", true, "Connect it again to see what is installed."],
    ["failed", "The install failed", true, "Try again, or restart the phone."],
    ["busy", "An install is already running", false, "Wait for it to finish."],
  ] as const)("has its own sentence for %s", async (cls, title, retry, sentence) => {
    await render();
    await click("Install on phone");
    await act(async () => fail(cls));
    await tick();
    expect(text()).toContain(title);
    expect(text()).toContain(sentence);
    // The phone may have finished the install: only these three know it did not change.
    if (!["storage", "refused", "signature"].includes(cls)) expect(text()).not.toContain(UNCHANGED);
    expect(button("Try again") !== undefined).toBe(retry);
  });

  it("an unknown error is a plain failure and never shows the phone's own text", async () => {
    await render();
    await click("Install on phone");
    await act(async () => fail("Failure [INSTALL_FAILED_INVALID_APK: /data/local/tmp/x.apk]"));
    await tick();
    expect(text()).toContain("The install failed");
    expect(text()).not.toContain("/data/local");
  });

  it("a signature clash has no button and says the money history would be lost", async () => {
    state = { state: "outdated", installed: "1.3.0", bundled: "1.4.0" };
    await render();
    await click("Update");
    await act(async () => fail("signature"));
    await tick();
    expect(text()).toContain("This PC cannot update the installed app");
    expect(text()).toContain("Removing it would also delete the money history on the phone, so nothing was changed.");
    expect(container.querySelector("button")).toBeNull();
    expect(text().toLowerCase()).not.toContain("uninstall");
  });

  it("says wireless debugging is unreachable when a wireless install loses the phone", async () => {
    await render("10.0.0.2:5555");
    await click("Install on phone");
    await act(async () => fail("disconnected"));
    await tick();
    expect(text()).toContain("Wireless debugging is not reachable. Turn it on on the phone.");
  });

  it("Try again starts the install again", async () => {
    await render();
    await click("Install on phone");
    await act(async () => fail("disconnected"));
    await tick();
    await click("Try again");
    expect(install).toHaveBeenCalledTimes(2);
    expect(text()).toContain("Installing AnyLeap Companion…");
  });

  it("drops an answer for a phone that is no longer shown", async () => {
    await render("R58M");
    await click("Install on phone");
    // The view moves to another phone while the install runs.
    state = { state: "outdated", installed: "1.0.0", bundled: "1.3.0" };
    await render("OTHER");
    expect(text()).toContain("Update AnyLeap Companion");
    await act(async () => finish({ state: "current", installed: "1.3.0" }));
    await tick();
    expect(text()).toContain("Update AnyLeap Companion");
    expect(text()).not.toContain("Installed");
  });

  it("reads the state when shown and when the phone's connection changes, not on a timer", async () => {
    vi.useFakeTimers();
    await render();
    expect(read).toHaveBeenCalledTimes(1);
    await act(async () => void (await vi.advanceTimersByTimeAsync(10 * 60_000)));
    expect(read).toHaveBeenCalledTimes(1);
    state = { state: "outdated", installed: "1.0.0", bundled: "1.3.0" };
    await act(async () => handlers["phone-link-status"]());
    await tick();
    expect(read).toHaveBeenCalledTimes(2);
    expect(text()).toContain("Update AnyLeap Companion");
  });

  it("a successful read clears an error", async () => {
    await render();
    await click("Install on phone");
    await act(async () => fail("failed"));
    await tick();
    expect(text()).toContain("The install failed");
    state = { state: "current", installed: "1.3.0" };
    await act(async () => handlers["phone-link-status"]());
    await tick();
    expect(text()).not.toContain("The install failed");
    state = { state: "missing", bundled: "1.3.0" };
    await act(async () => handlers["phone-link-status"]());
    await tick();
    expect(text()).toContain("AnyLeap Companion is not on Pixel");
    expect(text()).not.toContain("The install failed");
  });

  it("a signature error stays while the state is outdated and goes when it is not", async () => {
    state = { state: "outdated", installed: "1.3.0", bundled: "1.4.0" };
    await render();
    await click("Update");
    await act(async () => fail("signature"));
    await tick();
    await act(async () => handlers["phone-link-status"]());
    await tick();
    expect(text()).toContain("This PC cannot update the installed app");
    state = { state: "missing", bundled: "1.4.0" };
    await act(async () => handlers["phone-link-status"]());
    await tick();
    expect(text()).not.toContain("This PC cannot update the installed app");
    expect(text()).toContain("AnyLeap Companion is not on Pixel");
  });

  it("shows the running card when an install is already under way, and reads again when it ends", async () => {
    state = { state: "installing" };
    await render();
    expect(text()).toContain("Installing AnyLeap Companion…");
    expect(text()).toContain("Check the phone if it asks for permission.");
    expect((button("Installing…") as HTMLButtonElement).disabled).toBe(true);
    expect(install).not.toHaveBeenCalled();
    state = { state: "outdated", installed: "1.3.0", bundled: "1.4.0" };
    await act(async () => handlers["phone-link-install"]());
    await tick();
    expect(text()).toContain("Update AnyLeap Companion");
    expect(text()).not.toContain("Installing AnyLeap Companion…");
  });

  it("the event of the card's own failed install does not clear its error, in either order", async () => {
    // The answer first, then the event of that install.
    await render();
    await click("Install on phone");
    await act(async () => fail("storage"));
    await tick();
    await act(async () => handlers["phone-link-install"]());
    await tick();
    expect(text()).toContain("The phone is out of space");
    // A change of the connection ends it.
    await act(async () => handlers["phone-link-status"]());
    await tick();
    expect(text()).not.toContain("The phone is out of space");
    expect(text()).toContain("AnyLeap Companion is not on Pixel");

    // The event first (the card is busy), then the answer.
    await click("Install on phone");
    await act(async () => handlers["phone-link-install"]());
    await tick();
    await act(async () => fail("storage"));
    await tick();
    expect(text()).toContain("The phone is out of space");
    // A new click ends it too.
    await click("Try again");
    expect(text()).toContain("Installing AnyLeap Companion…");
    expect(text()).not.toContain("The phone is out of space");
  });

  it("a phone that does not answer has no card", async () => {
    read.mockRejectedValueOnce("refused");
    await render();
    expect(container.innerHTML).toBe("");
  });
});
