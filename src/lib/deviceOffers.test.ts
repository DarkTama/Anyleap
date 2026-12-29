import { describe, expect, it } from "vitest";
import {
  deviceOffers,
  flexWay,
  mirrorWay,
  NOTE_ALLOW,
  NOTE_FLEX_ALLOW,
  NOTE_FLEX_HELPER,
  NOTE_HELPER,
  NOTE_SOUND_ANDROID_11,
  NOTE_SOUND_ANDROID_OLD,
  runningOn,
  soundAndroidNote,
  type PhoneEntry,
} from "./deviceOffers";
import type { CompanionInfo, DeviceInfo, SavedDevice, SessionInfo } from "./types";

const companion: CompanionInfo = {
  deviceId: "abc",
  name: "Test Phone",
  connected: true,
  rttMs: 5,
  debug: null,
  foreignAdb: false,
  linkQuestion: null,
  camera: true,
  screen: true,
  pcSound: true,
};

const onAdb: DeviceInfo = {
  serial: "192.0.2.10:5555",
  hw_serial: "HW1",
  state: "device",
  model: "Model A",
  product: null,
  transports: { usb: null, wifi: "192.0.2.10:5555" },
};

const overLink: DeviceInfo = {
  serial: "companion-abc",
  hw_serial: "HW1",
  state: "companion",
  model: "Model A",
  product: null,
  transports: { usb: null, wifi: null },
  companion,
};

const savedPhone: SavedDevice = {
  id: "HW1",
  hw_serial: "HW1",
  label: "Saved Phone",
  host: "192.0.2.10",
  port: 5555,
  lastSerial: "192.0.2.10:5555",
};

const offers = (over: Partial<PhoneEntry>) =>
  deviceOffers({ device: null, saved: null, running: [], ...over });
const ids = (o: ReturnType<typeof deviceOffers>) => o.ready.map((r) => `${r.id}:${r.state}`);
const link = (patch: Partial<CompanionInfo>, device: Partial<DeviceInfo> = {}) => ({
  ...overLink,
  ...device,
  companion: { ...companion, ...patch },
});

const ADB_ALL = ["mirror:start", "flex:start", "hifi:start", "camera:start", "audio:start"];

describe("what is offered (SPEC-44 §4)", () => {
  it("debugging with the Companion: everything, nothing missing", () => {
    const o = offers({ device: { ...onAdb, companion } });
    expect(ids(o)).toEqual([...ADB_ALL, "pcSound:start"]);
    expect(o.missing).toBeNull();
    expect([o.companion, o.debugging, o.openPhone]).toEqual(["connected", "Wireless", true]);
  });

  it("debugging without the Companion: everything, and the Companion is missing", () => {
    const o = offers({ device: onAdb, saved: savedPhone });
    expect(ids(o)).toEqual(ADB_ALL);
    expect(o.missing).toBe("companion");
    expect([o.companion, o.openPhone]).toEqual(["none", true]);
  });

  it("Companion only: Show screen, Camera and PC sound on this phone, debugging is missing", () => {
    const o = offers({ device: overLink });
    expect(ids(o)).toEqual(["screen:start", "camera:start", "pcSound:start"]);
    expect(o.missing).toBe("debugging");
    expect([o.debugging, o.openPhone]).toEqual(["Not connected", true]);
  });

  it("Companion only with helper sound: Audio only joins the same rule (SPEC-50)", () => {
    const withSound = link({ control: { allowed: false, helper: true, sound: true } });
    expect(ids(offers({ device: withSound }))).toEqual([
      "screen:start",
      "camera:start",
      "audio:start",
      "pcSound:start",
    ]);
    // A phone that does not say it can send sound offers none.
    expect(ids(offers({ device: link({ control: { allowed: true, helper: true } }) }))).toEqual([
      "mirror:start",
      "camera:start",
      "pcSound:start",
    ]);
    // Never over adb alone, where Audio only is already among the adb rows.
    expect(ids(offers({ device: { ...onAdb, companion: { ...companion, control: { allowed: true, helper: true, sound: true } } } }))).toEqual([
      ...ADB_ALL,
      "pcSound:start",
    ]);
  });

  it("no path: nothing to start, Try now", () => {
    const o = offers({ device: link({ connected: false, camera: false, screen: false, pcSound: false }) });
    expect(o.ready).toEqual([]);
    expect(o.missing).toBe("try");
    expect([o.companion, o.openPhone]).toEqual(["offline", false]);
  });

  it("knows never paired for debugging from having neither a saved entry nor a hardware serial", () => {
    expect(offers({ device: link({}, { hw_serial: null }) }).neverPaired).toBe(true);
    expect(offers({ device: overLink }).neverPaired).toBe(false);
    expect(offers({ device: link({}, { hw_serial: null }), saved: savedPhone }).neverPaired).toBe(false);
  });

  it("an older Companion gets an update card without a start", () => {
    const o = offers({ device: link({ camera: false, screen: false, pcSound: false }) });
    expect(ids(o)).toEqual(["screen:update", "camera:update", "pcSound:update"]);
  });

  it("an older Companion does not take the camera away from debugging", () => {
    const o = offers({ device: { ...onAdb, companion: { ...companion, camera: false } } });
    expect(ids(o)).toContain("camera:start");
  });

  it("a saved phone that adb is not connected to has only the connect-first starts", () => {
    const o = offers({ saved: savedPhone });
    expect(o.ready.map((r) => r.state)).toEqual(["connect", "connect", "connect"]);
    expect(o.openPhone).toBe(false);
    expect(o.missing).toBe("try");
    expect(o.neverPaired).toBe(false);
  });

  it("a running session keeps its card when its path drops", () => {
    expect(ids(offers({ saved: savedPhone, running: ["flex"] }))).toEqual([
      "flex:running",
      "mirror:connect",
      "hifi:connect",
    ]);
    expect(ids(offers({ device: overLink, running: ["mirror", "camera"] }))).toEqual([
      "mirror:running",
      "screen:start",
      "camera:running",
      "pcSound:start",
    ]);
  });

  it("offers no view-only screen and no debugging row while the link question is open", () => {
    const o = offers({ device: link({ linkQuestion: { hwSerial: "HW2", model: "B" } }) });
    expect(ids(o)).toEqual(["camera:start", "pcSound:start"]);
    expect(o.missing).toBeNull();
  });

  it.each([
    [{ usb: "USB1", wifi: null }, "USB1", "USB"],
    [{ usb: null, wifi: "192.0.2.10:5555" }, "192.0.2.10:5555", "Wireless"],
    [{ usb: "USB1", wifi: "192.0.2.10:5555" }, "USB1", "USB and wireless"],
    [undefined, "USB1", "USB"],
  ])("names debugging %#", (transports, serial, label) => {
    expect(offers({ device: { ...onAdb, serial, transports } }).debugging).toBe(label);
  });

  it("says Off only when the Companion says wireless debugging is off", () => {
    const debug = { usb_enabled: false, wifi_enabled: false, adb_notice: false, wifi_port: null, foreign: false };
    expect(offers({ device: link({ debug }) }).debugging).toBe("Off");
    expect(offers({ device: link({ debug, connected: false }) }).debugging).toBe("Not connected");
    expect(offers({ device: { ...onAdb, state: "unauthorized" } }).debugging).toBe("Not connected");
  });
});

describe("what runs on this phone", () => {
  const session = (id: string, serial: string, mode: "display" | "camera" = "display"): SessionInfo => ({
    id,
    serial,
    mode,
    pid: 1,
    started_at: 0,
  });

  it("takes the kind from the mode it was started with, Mirror when unknown", () => {
    const running = runningOn(
      { device: onAdb, saved: savedPhone },
      [session("1", onAdb.serial), session("2", "other"), session("3", savedPhone.lastSerial)],
      { "1": "flex" },
      false,
    );
    expect(running).toEqual([
      { kind: "flex", sessionId: "1" },
      { kind: "mirror", sessionId: "3" },
    ]);
  });

  it("marks an open helper Mirror or Flex window as running for that phone", () => {
    const device = link({ control: { allowed: true, helper: true, flex: true } });
    expect(
      runningOn({ device, saved: null }, [], {}, false, { mirror: ["abc"], flex: ["abc"] }),
    ).toEqual([
      { kind: "mirror", sessionId: null, via: "helper" },
      { kind: "flex", sessionId: null, via: "helper" },
    ]);
    expect(
      runningOn({ device, saved: null }, [], {}, false, { mirror: ["other"], flex: [] }),
    ).toEqual([]);
  });

  it("finds a camera session under the stand-in serial after adb came back, and audio", () => {
    const running = runningOn(
      { device: { ...onAdb, companion }, saved: savedPhone },
      [session("vcam-1", "companion-abc", "camera")],
      {},
      true,
    );
    expect(running).toEqual([
      { kind: "camera", sessionId: "vcam-1" },
      { kind: "audio", sessionId: null },
    ]);
  });
});

describe("a saved wireless phone adb does not reach (SPEC-44 §4)", () => {
  const CONNECT = ["mirror:connect", "flex:connect", "hifi:connect"];

  it("offers the display modes, which connect first", () => {
    const o = offers({ saved: savedPhone });
    expect(ids(o)).toEqual(CONNECT);
    expect(o.missing).toBe("try");
  });

  it("offers them after what the Companion can do now", () => {
    expect(ids(offers({ device: overLink, saved: savedPhone }))).toEqual([
      "screen:start",
      "camera:start",
      "pcSound:start",
      ...CONNECT,
    ]);
  });

  it("not for a phone without a known address", () => {
    expect(ids(offers({ saved: { ...savedPhone, host: "", port: 0 } }))).toEqual([]);
    expect(ids(offers({ device: overLink }))).toEqual(["screen:start", "camera:start", "pcSound:start"]);
  });

  it("not while the phone says Wireless debugging is off", () => {
    const off = link({ debug: { wifi_enabled: false } as CompanionInfo["debug"] });
    expect(ids(offers({ device: off, saved: savedPhone }))).toEqual([
      "screen:start",
      "camera:start",
      "pcSound:start",
    ]);
  });
});

describe("which way Mirror goes (SPEC-45 §8)", () => {
  const way = (patch: Partial<CompanionInfo>, adb = false) => mirrorWay(adb, { ...companion, ...patch });
  const allowed = { allowed: true, helper: true };

  it("adb when it reaches the phone, whatever the phone allows", () => {
    expect(way({ control: allowed }, true)).toEqual({ via: "adb" });
  });
  it("nothing without a link, or while the link question is open", () => {
    expect(mirrorWay(false, undefined)).toEqual({ via: "none" });
    expect(way({ connected: false, control: allowed })).toEqual({ via: "none" });
    expect(way({ linkQuestion: { hwSerial: "HW1", model: "Model A" }, control: allowed })).toEqual({ via: "none" });
  });
  it("an update for a Companion that cannot show the screen", () => {
    expect(way({ screen: false })).toEqual({ via: "update" });
  });
  it("Show screen for a Companion that says nothing of control", () => {
    expect(way({})).toEqual({ via: "screen" });
    expect(way({ control: null })).toEqual({ via: "screen" });
  });
  it("the helper when the phone allows it and it runs", () => {
    expect(way({ control: allowed })).toEqual({ via: "helper" });
  });
  it("Show screen and what is missing: the permission", () => {
    expect(way({ control: { allowed: false, helper: true } })).toEqual({ via: "screen", note: NOTE_ALLOW });
  });
  it("Show screen and what is missing: the helper", () => {
    expect(way({ control: { allowed: true, helper: false } })).toEqual({ via: "screen", note: NOTE_HELPER });
  });
  it("Show screen and what is missing: both", () => {
    expect(way({ control: { allowed: false, helper: false } })).toEqual({
      via: "screen",
      note: `${NOTE_HELPER} ${NOTE_ALLOW}`,
    });
  });

  it("offers Mirror over the link instead of Show screen, also before connecting adb", () => {
    const device = link({ control: allowed });
    for (const saved of [null, savedPhone]) {
      const o = offers({ device, saved });
      expect(o.ready.find((c) => c.id === "mirror")).toEqual({ id: "mirror", state: "start", link: true });
      expect(o.ready.some((c) => c.id === "screen")).toBe(false);
    }
    expect(ids(offers({ device, saved: savedPhone }))).toEqual([
      "mirror:start",
      "camera:start",
      "pcSound:start",
      "flex:connect",
      "hifi:connect",
    ]);
  });

  it("says on Show screen what is missing", () => {
    const o = offers({ device: link({ control: { allowed: false, helper: true } }) });
    expect(o.ready.find((c) => c.id === "screen")).toEqual({ id: "screen", state: "start", note: NOTE_ALLOW });
  });
});

describe("which way Flex goes (SPEC-45 §8)", () => {
  const can = { allowed: true, helper: true, flex: true };
  const way = (patch: Partial<CompanionInfo>, adb = false) => flexWay(adb, { ...companion, ...patch });

  it("adb when it reaches the phone, whatever the phone allows", () => {
    expect(way({ control: can }, true)).toEqual({ via: "adb" });
  });
  it("nothing without a link, or while the link question is open", () => {
    expect(flexWay(false, undefined)).toEqual({ via: "none" });
    expect(way({ connected: false, control: can })).toEqual({ via: "none" });
    expect(way({ linkQuestion: { hwSerial: "HW1", model: "Model A" }, control: can })).toEqual({ via: "none" });
  });
  it("nothing for a Companion that says nothing of Flex", () => {
    expect(way({})).toEqual({ via: "none" });
    expect(way({ control: null })).toEqual({ via: "none" });
    expect(way({ control: { allowed: true, helper: true } })).toEqual({ via: "none" });
    expect(way({ control: { ...can, flex: false } })).toEqual({ via: "none" });
  });
  it("the helper when the phone allows it and it runs", () => {
    expect(way({ control: can })).toEqual({ via: "helper" });
  });
  it.each([
    [{ allowed: false }, NOTE_FLEX_ALLOW],
    [{ helper: false }, NOTE_FLEX_HELPER],
    [{ allowed: false, helper: false }, `${NOTE_FLEX_HELPER} ${NOTE_FLEX_ALLOW}`],
  ])("names what is missing: %o", (patch, note) => {
    expect(way({ control: { ...can, ...patch } })).toEqual({ via: "missing", note });
  });

  it("offers Flex over the link", () => {
    const o = offers({ device: link({ control: can }), saved: savedPhone });
    expect(o.ready.find((c) => c.id === "flex")).toEqual({ id: "flex", state: "start", link: true });
    expect(ids(o)).toEqual(["mirror:start", "flex:start", "camera:start", "pcSound:start", "hifi:connect"]);
  });

  it("shows a Flex card that says what is missing, after what can start", () => {
    const o = offers({ device: link({ control: { ...can, allowed: false } }) });
    expect(o.ready.find((c) => c.id === "flex")).toEqual({ id: "flex", state: "missing", note: NOTE_FLEX_ALLOW });
    expect(o.ready[o.ready.length - 1].id).toBe("flex");
  });

  it("keeps what is missing on the card that connects adb first", () => {
    const o = offers({ device: link({ control: { ...can, helper: false } }), saved: savedPhone });
    expect(o.ready.find((c) => c.id === "flex")).toEqual({ id: "flex", state: "connect", note: NOTE_FLEX_HELPER });
  });

  it("keeps a running Flex's card", () => {
    const o = offers({ device: link({ control: { ...can, allowed: false } }), running: ["flex"] });
    expect(o.ready.find((c) => c.id === "flex")?.state).toBe("running");
  });
});

describe("the phone's microphone card (SPEC-51)", () => {
  it("is offered for a Companion-only phone that says it can send its microphone", () => {
    const withMic = link({ control: { allowed: true, helper: true, mic: true } });
    expect(ids(offers({ device: withMic }))).toEqual(["mirror:start", "camera:start", "mic:start", "pcSound:start"]);
    // A phone that does not say it can offers none, and an older Companion never sees one.
    expect(ids(offers({ device: link({ control: { allowed: true, helper: true } }) }))).toEqual([
      "mirror:start",
      "camera:start",
      "pcSound:start",
    ]);
    expect(ids(offers({ device: link({ control: { allowed: false, helper: true, mic: false } }) }))).toEqual([
      "screen:start",
      "camera:start",
      "pcSound:start",
    ]);
  });

  it("is never offered over adb alone", () => {
    const withMic = { ...onAdb, companion: { ...companion, control: { allowed: true, helper: true, mic: true } } };
    expect(ids(offers({ device: withMic }))).toEqual([...ADB_ALL, "pcSound:start"]);
  });

  it("lists before PC sound on this phone", () => {
    const o = offers({ device: link({ control: { allowed: true, helper: true, mic: true } }) });
    const order = o.ready.map((r) => r.id);
    expect(order.indexOf("audio")).toBe(-1);
    expect(order.indexOf("mic")).toBeLessThan(order.indexOf("pcSound"));
  });
});

describe("the Android version note on Audio only (SPEC-50 §3.6)", () => {
  it("names the Android 11 requirement on 10 and older", () => {
    expect(soundAndroidNote("10")).toBe(NOTE_SOUND_ANDROID_OLD);
    expect(soundAndroidNote("9")).toBe(NOTE_SOUND_ANDROID_OLD);
    expect(soundAndroidNote("Android 10")).toBe(NOTE_SOUND_ANDROID_OLD);
    expect(NOTE_SOUND_ANDROID_OLD).toBe("Sound needs Android 11 or newer. The picture still comes.");
  });

  it("names the unlock on Android 11", () => {
    expect(soundAndroidNote("11")).toBe(NOTE_SOUND_ANDROID_11);
    expect(soundAndroidNote("11.0")).toBe(NOTE_SOUND_ANDROID_11);
    expect(NOTE_SOUND_ANDROID_11).toBe("Android 11 needs the phone unlocked when sound starts.");
  });

  it("says nothing on Android 12 and newer, or when the version is unknown", () => {
    expect(soundAndroidNote("12")).toBeNull();
    expect(soundAndroidNote("16")).toBeNull();
    expect(soundAndroidNote("")).toBeNull();
    expect(soundAndroidNote(null)).toBeNull();
    expect(soundAndroidNote(undefined)).toBeNull();
  });
});
