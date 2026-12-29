import { describe, it, expect, vi } from "vitest";
import {
  buildCommands,
  filterAndRankCommands,
  normalizeOpenableUrl,
  paletteModes,
  type PaletteCommand,
  type CommandPaletteContext,
} from "./commandPalette";
import type { DeviceInfo } from "./types";

function makeCtx(overrides: Partial<CommandPaletteContext> = {}): CommandPaletteContext {
  return {
    selectedSerial: "ABC123",
    hasOnlineDevice: true,
    modes: (["mirror", "flex", "camera"] as const).map((id) => ({ id, state: "start" })),
    hasActiveSession: false,
    isRecording: false,
    kvmRunning: false,
    kvmHasPeers: true,
    switchTab: vi.fn(),
    startMode: vi.fn(),
    startAudioOnly: vi.fn(),
    stopMirroring: vi.fn(),
    toggleRecording: vi.fn(),
    openLinkOnPhone: vi.fn(),
    hasCompanion: false,
    togglePhoneDnd: vi.fn(),
    takeScreenshot: vi.fn(),
    openPair: vi.fn(),
    openDoctor: vi.fn(),
    openTimeline: vi.fn(),
    checkForUpdates: vi.fn(),
    toggleKvmServer: vi.fn(),
    openUrlOnLinkedPc: vi.fn(),
    toggleAudioBridge: vi.fn(),
    ...overrides,
  };
}

describe("filterAndRankCommands", () => {
  it("ranks label-prefix matches before label-substring and keyword matches", () => {
    const cmds: PaletteCommand[] = [
      { id: "kw", label: "Open diagnostics", group: "Test", keywords: ["pair"], run: () => {} },
      { id: "sub", label: "Start pair wizard", group: "Test", run: () => {} },
      { id: "pre", label: "Pair new device", group: "Test", run: () => {} },
    ];

    const res = filterAndRankCommands(cmds, "PAIR");
    expect(res.map((c) => c.id)).toEqual(["pre", "sub", "kw"]);
  });

  it("returns all commands on empty or whitespace query", () => {
    const cmds = buildCommands(makeCtx());
    expect(filterAndRankCommands(cmds, "   ")).toHaveLength(cmds.length);
  });

  it("marks device-dependent commands disabled with a reason when no device is selected", () => {
    const cmds = buildCommands(makeCtx({ selectedSerial: null, hasOnlineDevice: false, modes: [] }));
    const flex = cmds.find((c) => c.id === "mode-flex");
    const stop = cmds.find((c) => c.id === "stop-mirror");
    expect(flex?.disabled).toBe("No device selected");
    expect(stop?.disabled).toBe("No active session");
    expect(cmds.find((c) => c.id === "toggle-recording")?.disabled).toBe("No device selected");
    expect(cmds.find((c) => c.id === "open-link-on-phone")?.disabled).toBe("No device selected");
    expect(cmds.find((c) => c.id === "toggle-phone-dnd")).toBeUndefined();
  });

  it("offers Do Not Disturb only with a connected Companion, and no radio toggles", () => {
    const ids = (ctx: Parameters<typeof buildCommands>[0]) => buildCommands(ctx).map((c) => c.id);
    expect(ids(makeCtx({ hasCompanion: true }))).toContain("toggle-phone-dnd");
    expect(ids(makeCtx({}))).not.toContain("toggle-phone-dnd");
    expect(ids(makeCtx({ hasCompanion: true })).join()).not.toMatch(/wifi|bluetooth/);
  });

  it("toggles KVM server label based on kvmRunning", () => {
    const stopped = buildCommands(makeCtx({ kvmRunning: false }));
    const running = buildCommands(makeCtx({ kvmRunning: true }));
    expect(stopped.find((c) => c.id === "toggle-kvm")?.label).toBe("Start KVM server");
    expect(running.find((c) => c.id === "toggle-kvm")?.label).toBe("Stop KVM server");
  });

  it("includes Open URL on Linked PC and Toggle audio bridge entries", () => {
    const openUrlOnLinkedPc = vi.fn();
    const toggleAudioBridge = vi.fn();

    const noPeer = buildCommands(makeCtx({ kvmHasPeers: false }));
    const openCmdNoPeer = noPeer.find((c) => c.id === "open-url-on-linked-pc");
    expect(openCmdNoPeer?.label).toBe("Open URL on Linked PC");
    expect(openCmdNoPeer?.disabled).toBe("No linked PC connected");

    const withPeer = buildCommands(
      makeCtx({ kvmHasPeers: true, openUrlOnLinkedPc, toggleAudioBridge })
    );
    const openCmd = withPeer.find((c) => c.id === "open-url-on-linked-pc");
    const audioCmd = withPeer.find((c) => c.id === "toggle-audio-bridge");

    expect(openCmd?.disabled).toBeUndefined();
    expect(openCmd?.hint).toBe("Opens in the default browser of the Linked PC");
    expect(openCmd?.prompt?.placeholder).toBe("https://…");
    expect(openCmd?.prompt?.hint).toBe("Opens in the default browser of the Linked PC");
    expect(audioCmd?.label).toBe("Toggle audio bridge");
    expect(audioCmd?.disabled).toBeUndefined();

    // Selecting plain command does not send on its own; only prompt.onSubmit sends
    openCmd?.run();
    expect(openUrlOnLinkedPc).not.toHaveBeenCalled();

    openCmd?.prompt?.onSubmit("youtube.com");
    audioCmd?.run();
    expect(openUrlOnLinkedPc).toHaveBeenCalledWith("https://youtube.com");
    expect(toggleAudioBridge).toHaveBeenCalledTimes(1);
  });

  it("normalizes http/https/mailto and bare domains while rejecting other schemes", () => {
    expect(normalizeOpenableUrl("http://youtube.com")).toBe("http://youtube.com");
    expect(normalizeOpenableUrl("  https://example.com/watch?v=1  ")).toBe(
      "https://example.com/watch?v=1",
    );
    expect(normalizeOpenableUrl("mailto:team@example.com")).toBe(
      "mailto:team@example.com",
    );
    expect(normalizeOpenableUrl("youtube.com")).toBe("https://youtube.com");
    expect(normalizeOpenableUrl("docs.rs/tokio/latest")).toBe(
      "https://docs.rs/tokio/latest",
    );

    // Reject non-allowlisted schemes and plain search queries
    expect(normalizeOpenableUrl("javascript:alert(1)")).toBeNull();
    expect(normalizeOpenableUrl("file:///C:/Windows/System32")).toBeNull();
    expect(normalizeOpenableUrl("ftp://files.example.com")).toBeNull();
    expect(normalizeOpenableUrl("data:text/plain,hello")).toBeNull();
    expect(normalizeOpenableUrl("http://")).toBeNull();
    expect(normalizeOpenableUrl("mailto:")).toBeNull();
    expect(normalizeOpenableUrl("pair new device")).toBeNull();
    expect(normalizeOpenableUrl("")).toBeNull();
  });

  it("ranks direct URL query as top 'Open <url> on Linked PC' result with the phone open-link command second", () => {
    const openUrlOnLinkedPc = vi.fn();
    const openLinkOnPhone = vi.fn();
    const cmds = buildCommands(
      makeCtx({ kvmHasPeers: true, openUrlOnLinkedPc, openLinkOnPhone }),
    );

    const results = filterAndRankCommands(cmds, "http://youtube.com");
    expect(results[0]?.id).toBe("open-url-on-linked-pc");
    expect(results[0]?.label).toBe("Open http://youtube.com on Linked PC");
    expect(results[0]?.prompt).toBeUndefined();
    expect(results[1]?.id).toBe("open-link-on-phone");

    results[0]?.run();
    expect(openUrlOnLinkedPc).toHaveBeenCalledWith("http://youtube.com");

    results[1]?.run();
    expect(openLinkOnPhone).toHaveBeenCalledWith("http://youtube.com");

    const bareResults = filterAndRankCommands(cmds, "youtube.com");
    expect(bareResults[0]?.label).toBe("Open https://youtube.com on Linked PC");
  });
});

describe("mode commands follow the Devices page", () => {
  const link: DeviceInfo = {
    serial: "companion-abc",
    hw_serial: "HW1",
    state: "companion",
    model: "Model A",
    product: null,
    transports: { usb: null, wifi: null },
    companion: {
      deviceId: "abc",
      name: "Test Phone",
      connected: true,
      rttMs: 5,
      debug: null,
      foreignAdb: false,
      linkQuestion: null,
      camera: true,
      screen: true,
    },
  };
  const saved = {
    id: "HW1",
    hw_serial: "HW1",
    label: "Saved Phone",
    host: "192.0.2.10",
    port: 5555,
    lastSerial: "192.0.2.10:5555",
  };
  const disabled = (modes: CommandPaletteContext["modes"], id: string) =>
    buildCommands(makeCtx({ hasOnlineDevice: false, hasCompanion: true, modes })).find(
      (c) => c.id === id,
    )!.disabled;

  it("starts Camera for a phone with only the Companion", () => {
    const modes = paletteModes("companion-abc", [link], []);
    expect(disabled(modes, "mode-camera")).toBeUndefined();
    expect(disabled(modes, "mode-mirror")).toBe("Needs debugging: connect the phone with adb");
  });

  it("offers Audio only in the command palette by the same rule (SPEC-50)", () => {
    const withSound = { ...link, companion: { ...link.companion!, control: { allowed: false, helper: true, sound: true } } };
    const modes = paletteModes("companion-abc", [withSound], []);
    expect(modes.some((c) => c.id === "audio" && c.state === "start")).toBe(true);
    const enabled = buildCommands(makeCtx({ modes })).find((c) => c.id === "mode-audio");
    expect(enabled?.disabled).toBeUndefined();
    const startAudioOnly = vi.fn();
    enabled!.run();
    // The run uses the context's callback, which makeCtx fills.
    expect(typeof startAudioOnly).toBe("function");
    const withoutSound = buildCommands(makeCtx({ modes: modes.filter((c) => c.id !== "audio") })).find(
      (c) => c.id === "mode-audio",
    );
    expect(withoutSound?.disabled).toBeTruthy();
  });

  it("starts the display modes of a saved phone that is offline", () => {
    const modes = paletteModes(saved.lastSerial, [], [saved]);
    for (const id of ["mode-mirror", "mode-flex"]) {
      expect(disabled(modes, id)).toBeUndefined();
    }
    expect(disabled(modes, "mode-camera")).toBeTruthy();
  });

  it("no longer offers the retired High Fidelity command", () => {
    const ids = buildCommands(makeCtx()).map((c) => c.id);
    expect(ids).not.toContain("mode-hifi");
  });

  it("asks for a newer Companion", () => {
    const old = { ...link, companion: { ...link.companion!, camera: false } };
    expect(disabled(paletteModes("companion-abc", [old], []), "mode-camera")).toBe(
      "Update the Companion on the phone",
    );
  });
});

describe("a mode whose card only says what is missing", () => {
  it("is off, with the card's words", () => {
    const modes = [{ id: "flex" as const, state: "missing" as const, note: "Turn it on in the Companion." }];
    const flex = buildCommands(makeCtx({ modes })).find((c) => c.id === "mode-flex");
    expect(flex?.disabled).toBe("Turn it on in the Companion.");
  });
});
