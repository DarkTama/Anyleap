import { describe, expect, it } from "vitest";
import { sessionFor, sessionIdFor } from "./sessionChoice";
import type { SessionInfo } from "./types";

const session = (id: string, over: Partial<SessionInfo>): SessionInfo => ({
  id,
  serial: "S1",
  pid: 1,
  started_at: 1,
  mode: "display",
  embedded: false,
  windowless: false,
  ...over,
});

// Newest last, so that "the first of the list" and "the newest" both miss the right one.
const app = session("app", { windowless: true, started_at: 9 });
const mirrored = session("mirrored", { embedded: true });
const floating = session("floating", { started_at: 2 });

describe("the session a control means", () => {
  it("is the one shown in the mirror window", () => {
    expect(sessionIdFor([app, mirrored], "S1", "embedded")).toBe("mirrored");
  });

  it("is the one the floating controls belong to", () => {
    expect(sessionIdFor([app, floating], "S1", "floating")).toBe("floating");
    // Two behind the controls: they follow the one started last.
    const later = session("later", { started_at: 3 });
    expect(sessionIdFor([floating, later], "S1", "floating")).toBe("later");
  });

  it("is never an app's own window elsewhere while there is another", () => {
    expect(sessionIdFor([app, mirrored], "S1")).toBe("mirrored");
  });

  it("needs no name when the phone has one session", () => {
    expect(sessionFor([app], "S1", "embedded")?.id).toBe("app");
    expect(sessionIdFor([app], "S1", "embedded")).toBeUndefined();
    expect(sessionIdFor([mirrored, session("x", { serial: "S2" })], "S1")).toBeUndefined();
  });

  it("prefers the mirroring to the phone's camera", () => {
    const camera = session("cam", { mode: "camera", embedded: true, started_at: 9 });
    expect(sessionIdFor([camera, mirrored], "S1", "embedded")).toBe("mirrored");
  });
});
