# Releasing AnyLeap

The release workflow ([.github/workflows/release.yml](../.github/workflows/release.yml))
builds the NSIS installer + portable ZIP and publishes a GitHub Release.

**It does NOT run on ordinary pushes to `main`** — only on:

1. a pushed tag matching `v*` (the normal path), or
2. a manual **Run workflow** from the Actions tab (`workflow_dispatch`).

If you push a commit and see no Actions run, that's by design — cut a release
with one of the methods below.

## Method 1 — `npm run release` (recommended)

```
npm run release
```

[scripts/release.ps1](../scripts/release.ps1) reads the version from
`src-tauri/tauri.conf.json`, tags the current commit as `v<version>`, and
pushes `main` + the tag. Guard rails: refuses on a dirty working tree or if
the tag already exists (local or origin), and warns if `package.json`
disagrees with `tauri.conf.json`.

## Method 2 — manual tag

```
git tag -a v0.4.0 -m "Release v0.4.0"
git push origin main v0.4.0
```

## Method 3 — GitHub UI, no terminal

Actions tab → **release** → **Run workflow** → branch `main`. The workflow
derives the tag from `tauri.conf.json` (`v<version>`), creates it at HEAD,
and releases under it. Same result as Method 1, useful from a browser.

## Before releasing: bump the version

Keep all four manifests on the same version:

| File | Used by |
|------|---------|
| `src-tauri/tauri.conf.json` | **Source of truth** — app `getVersion()`, update check, CI tag/ZIP name |
| `package.json` + `package-lock.json` | npm |
| `src-tauri/Cargo.toml` (+ `Cargo.lock` via `cargo check`) | Rust crate |

## The Android Companion: signing key (once)

A release contains the Companion only when four repository secrets are set. Without
them the release still builds, with a warning and without the Companion.

**One key, forever.** Android installs an update only when it is signed with the same key
as the installed app. If the key is lost or changed, everyone has to uninstall the
Companion first, and that deletes the Money history on the phone. Use the same key for
GitHub releases and for the store. In the store console this must be chosen: provide your own signing
key when app signing is set up. By default the store generates another one, and that cannot
be the same app as the one from GitHub.

1. Create the key in a folder **outside the repository**. `keytool` comes with any JDK; it
   asks for a password and a name (the name can be read by anyone who has the APK, so
   "AnyLeap" is enough):

   ```
   keytool -genkeypair -v -keystore anyleap-companion.jks -alias anyleap -keyalg RSA -keysize 4096 -validity 10000
   ```

2. Keep two copies of the file and the password in separate places, for example a password
   manager and an offline drive. GitHub cannot give a secret back.

3. Set the four secrets from that folder (PowerShell). The last three commands ask for the
   value, so no password ends up in the command history:

   ```powershell
   [Convert]::ToBase64String([IO.File]::ReadAllBytes("$PWD\anyleap-companion.jks")) | gh secret set ANDROID_KEYSTORE_BASE64 -R <owner>/<repo>
   gh secret set ANDROID_KEYSTORE_PASSWORD -R <owner>/<repo>
   gh secret set ANDROID_KEY_ALIAS -R <owner>/<repo>
   gh secret set ANDROID_KEY_PASSWORD -R <owner>/<repo>
   ```

   The alias is `anyleap`. The key password is the same as the keystore password unless
   `keytool` was told otherwise.

4. Check with a manual **Run workflow**: the run must not show the warning about the four
   secrets, and its test build must contain the `companion` folder.

Never commit the `.jks` file and never paste it or its password into an issue or a chat.

## Watching / retrying a run

```
gh run watch              # follow the current run
gh run list -w release    # recent release runs
gh run rerun <run-id>     # retry a failed run
```

A failed run can be retried without retagging. To redo a release from
scratch: delete the release and tag on GitHub (`gh release delete v0.4.0
--cleanup-tag`), then release again.
