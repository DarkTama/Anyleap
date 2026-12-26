import { describe, it, expect, beforeEach, vi } from "vitest";
import { useKvmStore } from "../kvmStore";
import { resetKvmPrefs } from "../kvmPrefs";
import * as kvmService from "@/services/kvmService";
import { useActivityStore } from "../activityStore";
import type { KvmPrefs, KvmSettingsConfig, KvmStatus } from "@/types/kvm";

// `init` subscribes to Rust events; there is no Rust here.
const events = new Map<string, (event: { payload: unknown }) => void>();
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
    events.set(name, handler);
    return () => {};
  }),
}));

const store = () => useKvmStore.getState();

const status: KvmStatus = {
  is_host_running: false,
  port: 4177,
  security_pin: "",
  connected_peers: [],
  is_input_trapped: false,
};

function prefs(): KvmPrefs {
  return {
    version: 1,
    settings: { ...store().settings, edgeResistanceMs: 250 } as KvmSettingsConfig,
    allowControl: false,
    placement: "top",
    autoLink: { bbb: { enabled: true, lastLinked: 5 } },
    layouts: {},
  };
}

/** Rust's snapshot; no prefs, so the values the loader set stay. */
const snapshot = () => ({
  prefs: null,
  topology: { computers: [], links: [] },
  linking: null,
  autoLinkBlocked: {},
  layoutNotice: null,
  saveError: null,
});

const OLD = {
  anyleap_kvm_settings: '{"edgeResistanceMs":250}',
  anyleap_kvm_allow_control: "false",
  anyleap_kvm_placement: "top",
  anyleap_kvm_auto_link: '{"bbb":{"enabled":true,"lastLinked":5}}',
  anyleap_kvm_layouts: "{}",
};

describe("link settings from the file", () => {
  beforeEach(() => {
    localStorage.clear();
    store().reset();
    resetKvmPrefs();
    vi.restoreAllMocks();
    for (const [k, v] of Object.entries(OLD)) localStorage.setItem(k, v);
    vi.spyOn(kvmService, "kvmGetStatus").mockResolvedValue(status);
    vi.spyOn(kvmService, "kvmListTrusted").mockResolvedValue([]);
    vi.spyOn(kvmService, "kvmSetPairingOpen").mockResolvedValue(undefined);
    vi.spyOn(kvmService, "kvmState").mockImplementation(async () => snapshot());
  });

  it("init imports localStorage once when Rust has no file", async () => {
    vi.spyOn(kvmService, "kvmPrefs")
      .mockResolvedValueOnce({ prefs: null, restored: false, startError: null })
      .mockResolvedValue({ prefs: prefs(), restored: false, startError: null });
    const bring = vi.spyOn(kvmService, "kvmPrefsImport").mockResolvedValue(prefs());
    const write = vi.spyOn(Storage.prototype, "setItem");

    await Promise.all([store().init(), store().init()]);
    await store().init();

    expect(bring).toHaveBeenCalledTimes(1);
    expect(bring).toHaveBeenCalledWith({
      settings: OLD.anyleap_kvm_settings,
      allowControl: "false",
      placement: "top",
      autoLink: OLD.anyleap_kvm_auto_link,
      layouts: "{}",
    });
    expect(store().settings.edgeResistanceMs).toBe(250);
    expect(store().autoLink.bbb.enabled).toBe(true);
    expect(store().placement).toBe("top");
    expect(store().error).toBeNull();
    expect(write).not.toHaveBeenCalled();
  });

  it("init does not import when Rust has a file", async () => {
    vi.spyOn(kvmService, "kvmPrefs").mockResolvedValue({ prefs: prefs(), restored: false, startError: null });
    const bring = vi.spyOn(kvmService, "kvmPrefsImport");
    await store().init();
    expect(bring).not.toHaveBeenCalled();
    expect(store().settings.edgeResistanceMs).toBe(250);
  });

  it("says when the settings came from an older copy", async () => {
    vi.spyOn(kvmService, "kvmPrefs").mockResolvedValue({ prefs: prefs(), restored: true, startError: null });
    await store().init();
    expect(store().error).toMatch(/restored from an older copy/);
  });

  it("shows why Allow control could not be switched on at start", async () => {
    vi.spyOn(kvmService, "kvmPrefs").mockResolvedValue({ prefs: prefs(), restored: false, startError: "port in use" });
    await store().init();
    expect(store().error).toBe("port in use");
  });

  it("shows a failed import and still uses what Rust holds", async () => {
    vi.spyOn(kvmService, "kvmPrefs")
      .mockResolvedValueOnce({ prefs: null, restored: false, startError: null })
      .mockResolvedValue({ prefs: prefs(), restored: false, startError: null });
    vi.spyOn(kvmService, "kvmPrefsImport").mockRejectedValue("disk full");
    await store().init();
    expect(store().error).toBe("disk full");
    expect(store().settings.edgeResistanceMs).toBe(250);
  });

  it("updateSettings sends only the patch", () => {
    const send = vi.spyOn(kvmService, "kvmUpdateSettings").mockResolvedValue(prefs());
    store().updateSettings({ continuityAudioVolume: 40 });
    expect(send).toHaveBeenCalledWith({ continuityAudioVolume: 40 });
    expect(store().settings.continuityAudioVolume).toBe(40);
  });

  it("a dragged slider keeps its place and Rust gets the last value last", async () => {
    const answers: (() => void)[] = [];
    const send = vi
      .spyOn(kvmService, "kvmUpdateSettings")
      .mockImplementation(() => new Promise((done) => answers.push(() => done(prefs()))));
    vi.spyOn(kvmService, "kvmGetStatus").mockResolvedValue(status);
    const old = prefs();
    vi.spyOn(kvmService, "kvmState").mockResolvedValue({ ...snapshot(), prefs: old });
    for (const volume of [41, 42, 43]) store().updateSettings({ continuityAudioVolume: volume });
    expect(send).toHaveBeenCalledTimes(1);
    await store().refreshStatus();
    expect(store().settings.continuityAudioVolume).toBe(43);
    expect(store().settings.edgeResistanceMs).toBe(250);
    answers[0]();
    await vi.waitFor(() => expect(send).toHaveBeenCalledTimes(2));
    expect(send).toHaveBeenLastCalledWith({ continuityAudioVolume: 43 });
    answers[1]();
    await vi.waitFor(async () => {
      await store().refreshStatus();
      expect(store().settings.continuityAudioVolume).toBe(old.settings.continuityAudioVolume);
    });
  });

  it("setAutoLink sends the choice to Rust", () => {
    const send = vi.spyOn(kvmService, "kvmSetAutoLink").mockResolvedValue(undefined);
    store().setAutoLink("bbb", true);
    expect(send).toHaveBeenCalledWith("bbb", true);
    expect(store().autoLink.bbb).toEqual({ enabled: true, lastLinked: 0 });
  });

  it("takes the snapshot of a kvm-state event and logs a made link", async () => {
    vi.spyOn(kvmService, "kvmPrefs").mockResolvedValue({ prefs: prefs(), restored: false, startError: null });
    vi.spyOn(kvmService, "kvmGetAudioState").mockRejectedValue("none");
    await store().init();

    vi.spyOn(kvmService, "kvmState").mockImplementation(async () => ({
      ...snapshot(),
      linking: "bbb",
      autoLinkBlocked: { ccc: "why" },
    }));
    events.get("kvm-state")!({ payload: { ...snapshot(), autoLinkBlocked: { ccc: "why" } } });
    expect(store().autoLinkBlocked).toEqual({ ccc: "why" });

    events.get("kvm-linked")!({ payload: { name: "Laptop", address: "10.0.0.2" } });
    expect(useActivityStore.getState().activities[0]).toMatchObject({
      title: "Connected KVM peer Laptop",
      detail: "10.0.0.2",
    });
  });
});
