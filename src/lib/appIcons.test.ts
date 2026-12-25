import { describe, expect, it } from "vitest";
import { createIconLoader, isCompanionOnly } from "./appIcons";

const gate = () => {
  let open!: () => void;
  const p = new Promise<void>((r) => (open = r));
  return { p, open };
};

describe("app icons", () => {
  it("loads at most two at a time and keeps every answer, also a miss", async () => {
    const g = gate();
    let running = 0;
    let peak = 0;
    let calls = 0;
    const load = createIconLoader(async (_s, pkg) => {
      calls++;
      running++;
      peak = Math.max(peak, running);
      await g.p;
      running--;
      return pkg === "c" ? null : `data:image/png;base64,${pkg}`;
    });
    const all = ["a", "b", "c", "d", "e"].map((p) => load.load("companion-x", p));
    await Promise.resolve();
    expect(running).toBe(2);
    g.open();
    expect(await Promise.all(all)).toEqual([
      "data:image/png;base64,a",
      "data:image/png;base64,b",
      null,
      "data:image/png;base64,d",
      "data:image/png;base64,e",
    ]);
    expect(peak).toBe(2);
    await load.load("companion-x", "a");
    expect(calls).toBe(5);
    expect(load.cached("companion-x", "a")).toBe("data:image/png;base64,a");
  });

  it("asks again for an icon that was missed, also after an error", async () => {
    let answer: string | null | "boom" = null;
    let calls = 0;
    const load = createIconLoader(async () => {
      calls++;
      if (answer === "boom") throw new Error("no");
      return answer;
    });
    expect(await load.load("s", "p")).toBeNull();
    answer = "boom";
    expect(await load.load("s", "p")).toBeNull();
    expect(load.cached("s", "p")).toBeUndefined();
    answer = "data:image/png;base64,Z";
    expect(await load.load("s", "p")).toBe("data:image/png;base64,Z");
    expect(await load.load("s", "p")).toBe("data:image/png;base64,Z");
    expect(calls).toBe(3);
  });

  it("a failing fetch is a miss, not an error", async () => {
    const load = createIconLoader(async () => {
      throw new Error("no");
    });
    expect(await load.load("s", "p")).toBeNull();
  });

  it("only a Companion serial has no adb", () => {
    expect(isCompanionOnly("companion-abc")).toBe(true);
    expect(isCompanionOnly("R58M123")).toBe(false);
  });
});
