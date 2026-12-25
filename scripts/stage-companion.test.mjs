import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { isSigned, stage } from "./stage-companion.mjs";

const meta = (code, name, id = "dev.anyleap.companion") =>
  JSON.stringify({
    version: 3,
    applicationId: id,
    variantName: "release",
    elements: [{ type: "SINGLE", versionCode: code, versionName: name, outputFile: "app-release.apk" }],
  });

function dirWith(apkName, apk, metadata) {
  const d = fs.mkdtempSync(path.join(os.tmpdir(), "stage-"));
  fs.writeFileSync(path.join(d, apkName), apk);
  if (metadata) fs.writeFileSync(path.join(d, "output-metadata.json"), metadata);
  return d;
}

const SIGNED = Buffer.from("PK..data..APK Sig Block 42..more");

describe("stage-companion", () => {
  it("copies a signed apk with its metadata", () => {
    const d = dirWith("app-release.apk", SIGNED, meta(10300, "1.3.0"));
    const out = path.join(d, "out");
    expect(stage(path.join(d, "app-release.apk"), out)).toMatchObject({ versionCode: 10300, versionName: "1.3.0" });
    expect(fs.readFileSync(path.join(out, "companion.apk"))).toEqual(SIGNED);
    expect(JSON.parse(fs.readFileSync(path.join(out, "output-metadata.json"), "utf8")).applicationId).toBe(
      "dev.anyleap.companion",
    );
  });

  it("refuses an unsigned apk, by name and by content", () => {
    const named = dirWith("app-release-unsigned.apk", SIGNED, meta(1, "1.0.0"));
    expect(() => stage(path.join(named, "app-release-unsigned.apk"), path.join(named, "o"))).toThrow(/not signed/);
    const bare = dirWith("app-release.apk", Buffer.from("PK plain zip"), meta(1, "1.0.0"));
    expect(() => stage(path.join(bare, "app-release.apk"), path.join(bare, "o"))).toThrow(/not signed/);
    expect(isSigned(Buffer.from("x META-INF/CERT.RSA y"))).toBe(true);
    expect(fs.existsSync(path.join(bare, "o"))).toBe(false);
  });

  it("refuses metadata of another package or without a version", () => {
    const other = dirWith("a.apk", SIGNED, meta(1, "1.0.0", "dev.other.app"));
    expect(() => stage(path.join(other, "a.apk"), path.join(other, "o"))).toThrow(/metadata/);
    const none = dirWith("a.apk", SIGNED, undefined);
    expect(() => stage(path.join(none, "a.apk"), path.join(none, "o"))).toThrow();
    const odd = dirWith("a.apk", SIGNED, meta(1, "1.0; rm"));
    expect(() => stage(path.join(odd, "a.apk"), path.join(odd, "o"))).toThrow(/versionName/);
  });
});
