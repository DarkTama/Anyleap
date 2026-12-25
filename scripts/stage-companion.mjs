// Copies a signed Companion APK and its output-metadata.json to src-tauri/binaries/companion/
// (ignored by git) for the optional bundle overlay src-tauri/companion.conf.json.
// Usage: node scripts/stage-companion.mjs <path to the signed apk>
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const PACKAGE = "dev.anyleap.companion";
const here = path.dirname(fileURLToPath(import.meta.url));
export const DEFAULT_OUT = path.join(here, "..", "src-tauri", "binaries", "companion");

/** True when the APK carries a signature: a v2+ signing block or a v1 signature file. */
export function isSigned(apkBytes) {
  if (apkBytes.includes("APK Sig Block 42")) return true;
  // v1: META-INF/<name>.RSA|DSA|EC entries are stored with their names in the zip directory.
  return /META-INF\/[^\0/]+\.(RSA|DSA|EC)/.test(apkBytes.toString("latin1"));
}

export function readMetadata(file) {
  const meta = JSON.parse(fs.readFileSync(file, "utf8"));
  const el = meta.elements?.[0];
  if (meta.applicationId !== PACKAGE || !el || !Number.isInteger(el.versionCode) || el.versionCode < 1) {
    throw new Error(`${file} is not the metadata of ${PACKAGE}`);
  }
  if (!/^[0-9A-Za-z.+_-]{1,32}$/.test(el.versionName ?? "")) {
    throw new Error(`${file} has no usable versionName`);
  }
  return el;
}

/** Stages the pair; refuses an unsigned APK or metadata that does not match the package. */
export function stage(apk, out = DEFAULT_OUT) {
  const bytes = fs.readFileSync(apk);
  if (path.basename(apk).includes("unsigned") || !isSigned(bytes)) {
    throw new Error(`${apk} is not signed; a release build without the signing key is not bundled`);
  }
  const metaFile = path.join(path.dirname(apk), "output-metadata.json");
  const el = readMetadata(metaFile);
  fs.rmSync(out, { recursive: true, force: true });
  fs.mkdirSync(out, { recursive: true });
  fs.copyFileSync(apk, path.join(out, "companion.apk"));
  fs.copyFileSync(metaFile, path.join(out, "output-metadata.json"));
  return { versionCode: el.versionCode, versionName: el.versionName, bytes: bytes.length };
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    const apk = process.argv[2];
    if (!apk) throw new Error("usage: node scripts/stage-companion.mjs <signed apk>");
    const r = stage(apk);
    console.log(`staged Companion ${r.versionName} (code ${r.versionCode}, ${r.bytes} bytes)`);
  } catch (e) {
    console.error(String(e.message ?? e));
    process.exit(1);
  }
}
