import { describe, expect, it } from "vitest";
import { flexHomeCopy } from "./flexHome";

describe("flexHomeCopy", () => {
  it("says nothing when AnyFlex is ready", () => {
    expect(flexHomeCopy("ready")).toBeNull();
  });

  it("shows Opening AnyFlex on the phone while it starts", () => {
    const copy = flexHomeCopy("opening");
    expect(copy).toEqual({
      kind: "opening",
      text: "Opening AnyFlex on the phone",
      buttons: [],
    });
  });

  it("asks for the Companion when it is missing or too old", () => {
    const copy = flexHomeCopy("missingCompanion")!;
    expect(copy.kind).toBe("problem");
    expect(copy.text).toMatch(/Companion/);
    expect(copy.buttons.map((b) => b.label)).toEqual(["Choose an app", "Get the Companion"]);
    expect(copy.buttons.map((b) => b.id)).toEqual(["chooseApp", "getCompanion"]);
  });

  it("offers Mirror when the phone refused the app start", () => {
    const copy = flexHomeCopy("refused")!;
    expect(copy.kind).toBe("problem");
    expect(copy.text).toMatch(/refused/i);
    expect(copy.buttons.map((b) => b.label)).toEqual(["Choose an app", "Use Mirror instead"]);
    expect(copy.buttons.map((b) => b.id)).toEqual(["chooseApp", "useMirror"]);
  });

  it("offers an app when AnyFlex did not open", () => {
    const copy = flexHomeCopy("failed")!;
    expect(copy.kind).toBe("problem");
    expect(copy.buttons.map((b) => b.label)).toEqual(["Choose an app"]);
    expect(copy.buttons.map((b) => b.id)).toEqual(["chooseApp"]);
  });
});
