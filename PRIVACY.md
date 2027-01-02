# AnyLeap Privacy Policy

> **Summary**
>
> **AnyLeap runs on your computers and, if you install the Companion, on your phone. It has no account, no cloud, and no tracking.**
>
> AnyLeap connects your Android phone and Windows PCs directly over USB or your own local network. Your screen, audio, files, clipboard, and notifications stay on your devices. The only internet requests AnyLeap makes on its own are optional update checks to GitHub.

*Last updated: 2027-01-03 (v2.0.0: phone helper Mirror/Flex/taskbar, direct Helper TLS 1.3 media channel, phone sound and microphone over Companion, helper clipboard sync, and optional Windows virtual output devices)*

---

## 1. What data AnyLeap accesses and why

AnyLeap processes only the data needed for the features you use:

- **Phone screen, camera, and audio:** Streamed live from your Android phone over USB or local Wi-Fi when you start a mirroring, camera, or audio-only session so you can view and control your device on your PC.
- **Phone camera without debugging (Companion):** The PC can only ask. The phone shows a notification naming the PC, and the camera stays off until you tap **Start camera**; every new session needs that tap. While a PC has the camera, the phone shows AnyLeap's notification with **Stop** next to Android's own camera sign. The same PC can change lens, size or torch, or reconnect within 60 seconds, without another tap; no other PC gets the camera in that time. Pictures go only to that PC and are not stored on the phone; the PC keeps only the photos you take. No microphone sound is sent this way.
- **Phone screen without debugging (Companion, view only):** The PC can only ask. The phone shows a notification naming the PC, and nothing is captured until you tap **Show screen** and then agree to Android's own question, where you choose the whole screen or one app. Every new session needs both. **Everything on what you share is seen, notifications included**; apps that forbid screenshots stay black, and newer Android versions hide some private content themselves. While it lasts the phone shows Android's sharing sign and AnyLeap's notification with **Stop**. That notification, and a camera request that arrives while the screen is shared, show their text (the PC's name) also on a lock screen set to hide notification content, because Android would otherwise hide the buttons from you. The same PC can reconnect within 60 seconds without another tap; no other PC gets the screen in that time. Pictures go only to that PC and are stored on neither side; without the phone helper there is no sound, while with it the phone's sound can follow the same session (see the next entry). In a build with the phone helper (not yet in a release) and with the helper set up, your tap on **Show screen** alone starts it: the helper records the whole screen, Android asks nothing more, and AnyLeap's notification with **Stop** is shown while it lasts. The screen stays on, dimmed, while pictures are sent.
- **Controlling the phone without debugging (Companion with the phone helper):** Off for every PC until you turn on **May control this phone** on that PC's page in the Companion. That PC can then see the whole screen and control the phone at any time it is connected, without a question; a notification names the PC and has **Stop**. Real-time video, audio and input travel directly from the phone helper to that PC over a certificate-pinned TLS 1.3 connection authenticated by a single-use token (falling back to the Companion QUIC link if unreachable); no tokens, media or input are logged. A locked phone stays locked, and the lock screen can be used from the PC as with a finger. What you type in the PC window, or paste there, goes to the phone and is not logged. Text the virtual keyboard cannot type is pasted through the phone's clipboard; what the clipboard held is put back when it can be read, else the pasted text stays there. The same switch lets that PC start **Flex** through the helper: a second screen the phone makes for it, on which it can open apps from the phone's app list and control them. With **Keep Flex on when the phone is locked** (on by default) that Flex goes on while the phone is locked, so anyone at the PC can go on using its window. When Flex ends, AnyLeap restarts the phone's launcher unless that is switched off in the PC's Flex settings.
- **This PC's sound on a phone (Companion):** When you start **PC sound on this phone**, AnyLeap streams what this PC plays, without its own sound, to that phone over the encrypted Companion link. The phone asks before a PC does it for the first time and keeps the answer per PC (**May play sound here**). Nothing is recorded on either device.
- **The phone's sound on the PC (Companion):** When you start Mirror through the phone helper, **Show screen** or **Audio only**, the phone's sound goes only to that paired PC over the encrypted Companion link (protocol 14, with the phone helper for Mirror and Show screen; Audio only works on a phone with Android 11+). A public ongoing notice on the phone names the PC and has **Stop**. The phone checks the per-PC right **May send this phone's sound to this PC** for every session; without it, it asks once per start. Sound content, PCM bytes and per-packet sizes are never logged or stored.
- **The phone's microphone on the PC (Companion):** When you start **Phone microphone** on the PC, the phone captures its microphone and streams raw PCM to that paired PC over the encrypted Companion link (protocol 15), with no debugging and no phone helper. The phone checks the per-PC right **May use this phone's microphone** (off by default) for every session; the microphone permission is requested only when you allow it, never at install. A public ongoing notice with **Stop** is shown while the microphone is sent; nothing is recorded, stored or logged.
- **Clipboard while controlling a phone through the helper (Companion):** While a controlled Mirror or Flex runs over the phone helper, text copied on the phone goes to that PC automatically. It travels over the existing text transfer, is capped at 64 KiB of UTF-8, is suppressed when it echoes text the PC just wrote, and is never logged. It is sent only while that PC holds control permission and the session is running.
- **Windows output devices (optional):** With Synchronous Audio Router installed by you, AnyLeap creates a temporary local playback device for PC sound on the phone or for the audio bridge to a Linked PC. No audio content, PCM bytes, device paths or personal data are logged; logs hold state and result codes only. The Synchronous Audio Router driver is installed by the user and is not bundled in AnyLeap.
- **Phone device info and status:** Model, brand, Android version, hardware serial, battery level, storage/RAM usage, Wi-Fi/cellular signal, screen state, whether the phone allows apps on a second screen (only the state: works, should work or not supported), and active call state, read over ADB or sent by the Companion, to display the Devices and Phone Overview tabs and reconnect wirelessly.
- **What Flex costs the phone:** While the taskbar of a Flex window is shown, AnyLeap reads, more often while **Phone load** is open, processor and memory use (of the whole phone, and per app open in Flex), battery level and current, and temperature. Kept in memory for that session only; never stored, logged or sent on. Without debugging the phone reads this itself, through its helper, and sends that PC only the figures and the apps open on its Flex.
- **Phone notifications and chat messages:** Sent by the Companion to the PCs you allow, for the apps you leave switched on there, so you can read, answer and dismiss them on your PC. By default they are kept in memory only and cleared when your phone disconnects or AnyLeap exits. They are stored, encrypted, only if you turn on saving on this PC or set a history period in the Companion (see section 5).
- **Money:** The Companion reads the notifications of the bank and wallet apps you choose, keeps the resulting transactions encrypted on the phone, and sends them to the PCs you allow. You can also add transactions yourself, on the phone or on a PC: amount, currency, category, an optional note and the time (see section 5).
- **Phone photos, videos, files, and installed apps:** The Companion shows a PC only the photos and videos you allow (all, or the ones you pick; off by default) without the location a camera wrote, as far as Android removes it; location added by an editing program can remain. Files and text go to a PC when you share them, and to the phone when you send them there; files dropped onto a mirror window go over ADB. The Companion sends the list of installed apps so notifications and the app launcher show readable names.
- **Shared Mouse & Keyboard (PC-to-PC):** When you link two PCs, AnyLeap captures mouse movement, clicks, keyboard input, monitor layout (with the physical size of each screen), and (if enabled) clipboard text/images, files, audio, and lock/sleep events on one PC to forward them directly to your other paired PC.
- **Diagnostics logs (opt-in, off by default):** When you enable **Record a diagnostics log** in **Settings → Advanced**, AnyLeap records low-level input, focus, and transfer timing events to help troubleshoot issues. Window titles are never logged, regular typed keys are redacted to key categories (such as `letter` or `digit`), and filenames/paths are replaced with one-way short hashes.

---

## 2. Where data is stored and for how long

AnyLeap stores configuration, caches, and user-saved files locally on your PC:

| Data | Location on Windows | Retention / Cleanup |
|---|---|---|
| **App preferences, mode defaults, saved phones, nicknames, activity timeline** | `%APPDATA%\id.co.dak.anyleap\settings.json` | Kept until you edit/forget them or delete the data folder; activity timeline is capped at 200 entries. |
| **Pinned phone apps** | `%APPDATA%\id.co.dak.anyleap\phone_hub_apps.json` | Kept until you unpin them or delete the data folder. |
| **Companion pairing: this PC's key, paired phones, their app lists** | `%APPDATA%\id.co.dak.anyleap\phone_link\` | A phone is removed when you unpair it; the key stays until you delete the data folder. |
| **PC-to-PC pairing keys & trusted peer fingerprints** | `%APPDATA%\id.co.dak.anyleap\kvm_identity.der`, `kvm_identity.key`, `kvm_trusted_peers.json` | Kept until you click **Forget** in Computers or delete the data folder. |
| **Shared Mouse & Keyboard settings, automatic link and screen layout per PC** | `%APPDATA%\id.co.dak.anyleap\kvm_prefs.json` and its previous copy `kvm_prefs.json.bak` (an unreadable file is kept as `kvm_prefs.json.bad-*`) | Kept until you delete the data folder; **Forget** in Computers removes that PC's automatic link and layouts, and the next saved change removes them from the previous copy. |
| **Update check cache; Shared Mouse & Keyboard settings of version 1.4.0 and older** | `%LOCALAPPDATA%\id.co.dak.anyleap\EBWebView` (`localStorage`) | Kept until cleared or app data is removed; update metadata cache refreshes every 30 minutes. The old settings are copied once to the file above and no longer changed. |
| **Gallery thumbnails and opened media caches** | `%LOCALAPPDATA%\id.co.dak.anyleap\phone_link_media\`, `phone_hub_media\` | Automatically evicted (oldest first) at 100 MB (thumbnails) and 500 MB (opened media). The folders `phone_hub_thumbs\` and `photos\` of versions before 1.4.0 are no longer used and are not removed by themselves; you can delete them. |
| **Opt-in diagnostics logs** | `%LOCALAPPDATA%\id.co.dak.anyleap\logs\kvm-debug.log` (and `.log.1`) | Rotates at 5 MB (max 2 files), expires automatically after **7 days**, and can be wiped anytime via **Delete logs**. |
| **Cross-PC transfer staging & temporary opened files** | `%LOCALAPPDATA%\AnyLeap\staging\` (and `_cursors\`) | Capped at 4,096 MB total; finished transfers/temp `open-*` files expire after **24 hours**; cancelled transfers delete immediately. |
| **Audio mute crash-recovery marker** | `%LOCALAPPDATA%\AnyLeap\audio_mute_marker.json` | Deleted automatically when audio bridging stops or on next startup. |
| **Screenshots, downloaded phone files, & large PC transfers** | `%USERPROFILE%\Downloads\AnyLeap\` (configurable) | Kept until you move or delete them. |
| **Screen recordings** | `%USERPROFILE%\Videos\AnyLeap\` | Kept until you move or delete them. |
| **Explorer "Open on Linked PC" menu entry (if enabled)** | `HKCU\Software\Classes\*\shell\AnyLeapOpenOnLinked` | Removed when you turn off the setting or uninstall AnyLeap. |
| **Phone notifications & chat conversations** | Memory (RAM) only, unless you opt in | Cleared on phone disconnect or app exit. |
| **Saved notification history (opt-in)** | `%LOCALAPPDATA%\id.co.dak.anyleap\phone_hub_history.v1.dpapi` (encrypted) | Per app on this PC, or set for all PCs in the Companion: 7, 30, or 90 days, then removed automatically. Delete per app or all at once in **Settings → General**. |
| **Money: transactions sent by a paired phone, or read on this PC (opt-in)** | `%LOCALAPPDATA%\id.co.dak.anyleap\phone_hub_transactions.v1.dpapi` (encrypted) | Amount, direction, category, time and app for money-source notifications, and for transactions added by hand also the note you typed; changes made here that still wait for the phone; 1 year by default (see section 5). |
| **On the phone: Companion pairings, settings, Money history** | The Companion's private app storage; the pairing key and Money are encrypted with the Android Keystore | Money includes what you add by hand and the ids (no amounts or text) of up to 500 deleted hand-added transactions. Left out of Android backups. Removed when you uninstall the Companion or clear its data. |
| **On the phone: AnyFlex wallpaper** | `flex-wallpaper.jpg` and `flex-wallpaper.json` in the Companion's private app storage | A copy of the picture you picked, scaled to at most 2560 px and newly encoded, so location, camera and other metadata are removed. Left out of Android backups, never sent to a PC, never logged. Removed by **Back to default** or by uninstalling the Companion. |

AnyLeap does **not** create or upload crash dump files, and it includes **zero analytics, telemetry, or tracking SDKs**.

---

## 3. What leaves your PC

- **To your own linked PC (LAN only):** When Shared Mouse & Keyboard is active, discovery beacons (computer ID, computer name, port, and screen dimensions) are broadcast on your local subnet over UDP port 4179. Once linked, all mouse/keyboard input, clipboard items, files, audio, and session signals travel directly over your local network via mutually authenticated **TLS 1.3 / QUIC** (UDP port 4177), verified by a one-time 6-digit pairing code and pinned SHA-256 certificate fingerprints. Nothing passes through external servers or relays.
- **To your own Android phone (USB or LAN only):** Commands, video/audio streams, and files travel directly between your PC and phone over USB or local Wi-Fi ADB (the camera and the view-only screen of a phone without debugging go over the Companion link below).
- **Between the Companion and your paired PCs (LAN only):** The phone opens a mutually authenticated **TLS 1.3 / QUIC** link to each paired PC (UDP port 4181), with certificates pinned when you pair by QR code or PIN. It finds PCs through the same discovery beacon (UDP port 4179). For each PC you choose in the Companion whether it gets Notifications, Money and Photos; nothing of these is sent after a new pairing until you have answered. The camera has no switch: its pictures go to a paired PC only after you tap **Start camera** for that PC. The screen goes to a PC after you tap **Show screen** (and agree to Android's own question, unless the phone helper shows it), or without a question to a PC for which you turned on **May control this phone**. **Add to the phone** on a PC's Money page sends that PC's own transactions to the phone, only when you click it. Transactions you add, change or delete by hand on a PC are sent to the phone, and from there to every PC whose Money switch is on. The phone's sound and microphone go only to the paired PC that asked, over the same encrypted link. The Companion connects to nothing on the internet.
- **Update checks (GitHub only):** If **Check for updates on launch** is enabled (or you click **Check now**), AnyLeap requests release metadata from `https://api.github.com/repos/DarkTama/Anyleap/releases` and signed installer manifests from `https://github.com/DarkTama/Anyleap/releases/latest/download/latest.json` (verified with Minisign Ed25519 signatures). Only standard HTTPS request headers and your IP address (as required for any HTTPS connection) reach GitHub; no device serials, usage metrics, or personal identifiers are sent. You can turn off automatic update checks in **Settings → General**.
- **Links you explicitly click:** Clicking **Open privacy policy** or a release note link opens `github.com` in your default web browser.

---

## 4. Opt-in features

Several features stay **off by default** until you turn them on:

- **Allow other PCs to control this PC** (Computers tab)
- **Record a diagnostics log** (Settings → Advanced)
- **Drag and drop files between PCs (Experimental)** (Settings → Clipboard & files)
- **Start with Windows** (Settings → General)
- **Photos for each PC**, **May manage settings**, **May control this phone**, **May play sound here**, **May send this phone's sound to this PC**, **May use this phone's microphone** and the **notification history period for PCs** (on the phone, in the Companion)
- **Money sources** (on the phone, in the Companion, or in Settings → General)
- **Show phone notifications on this PC** (Settings → General)
- **Save notifications on this PC** and **Capture notifications while the Phone tab is closed** (Settings → General → Phone notifications & Money)
- **Ask where to save each time** (Settings → Clipboard & files)
- **Play Linked PC audio on this PC**, **Lock both PCs together**, and **Sleep both PCs together** (Settings → Audio, media & power)

You can also disable **Check for updates on launch**, **Share copied text**, **Share copied images**, **Copy and paste files between PCs**, and **Add "Open on Linked PC" to the right-click menu** at any time in **Settings**.

---

## 5. Opt-in notification storage (SPEC-33)

AnyLeap can keep a history of selected phone notifications on this PC. This is **off by default**.

- **Two ways to turn it on:** **Save notifications on this PC** (Settings → General → Phone notifications & Money), or a history period in the Companion, which asks every PC that gets your notifications to keep them for 7, 30 or 90 days. Choosing **Off** in the Companion also stops the PC's own saving for that phone. Turning saving off stops new writes; it does not silently erase what was already saved, so use **Delete all** if you want it gone.
- **Per-app choice on the PC:** Every app starts at **Don't keep** (memory only). You can switch an app to **Keep history** (7, 30, or 90 days) or **Transactions only**.
- **Encryption:** Saved data is encrypted with **Windows DPAPI** for your Windows user account and stored under `%LOCALAPPDATA%` (not the roaming profile). It is never sent to your linked PC. If the files cannot be decrypted (for example after copying them to another PC), AnyLeap refuses to read them and offers to delete and start fresh.
- **What DPAPI does not protect against:** other programs running under your own Windows account can ask Windows to decrypt the same data. Keep your account password private and your PC free of untrusted software.
- **Automatic cleanup:** History older than the app's chosen period is removed when AnyLeap starts and after new items are saved. Changing an app from **Keep history** to **Transactions only** removes its saved history; changing it to **Don't keep** asks whether to delete what was saved (selected by default).
- **Deleting:** Use the per-app **Delete** button or **Delete all** in **Settings → General**.
- **Capture while the Phone tab is closed:** Optional and off by default. When on, AnyLeap reads notifications whenever your phone is connected, so history is not limited to the time the Phone tab is open.
- **Local Hide:** Hiding a notification in AnyLeap only hides it in AnyLeap. **Dismiss on phone** removes it on the phone.

- **Money from the Companion:** The phone reads the apps you choose as Money sources, also while no PC is connected, and sends the transactions to every PC whose Money switch is on. Those PCs keep them encrypted even when **Save notifications on this PC** is off, for the time set on the phone. Turning the switch off stops new data but does not delete what a PC already has; use **Delete all** there.
- **Money added by hand:** What you type (amount, currency, category, note, time) is stored like every other transaction: encrypted with the Android Keystore on the phone and with DPAPI on each PC, aged out by the same retention, and sent only to PCs whose Money switch is on. A PC keeps a change it could not send yet in the same encrypted file. When you delete such a transaction, the phone keeps its random id (nothing else, at most 500, the oldest dropped first) and sends that list with each sync, so your PCs delete it too. An older AnyLeap on a PC keeps the deleted row until it is updated. While you type on the phone, Android keeps the fields in its saved screen state so a rotation or a restart does not lose them; with the Money lock on, the window is hidden from screenshots and the recent-apps picture. Typed values are never written to a log or shown in a notification.
- **Money read on this PC:** For apps with an enabled money source (Bank, E-wallet, Paylater, or Credit card) and set to **Transactions only** or **Keep history**, AnyLeap reads matching notifications on this PC and keeps only the direction (in or out), amount, currency, category, time, app, and source. It never stores the notification text, sender or merchant names, or account and card numbers: names are turned into a salted one-way hash used only to recognise repeats, and multiple cards are told apart by a salted hash of their last digits, which are then discarded. Promotions and reminders that match no rule are not counted. The same rules apply on the phone. Money totals are an estimate.
- **Money retention:** Transactions a PC read itself are kept for 1 year by default (2 years or Forever are optional) and are removed with the app's **Delete** button or **Delete all**.

---

## 6. How to delete everything

1. **Delete saved notifications in-app:** Open **Settings → General → Phone notifications & Money** and click **Delete all**.
2. **Delete diagnostics logs in-app:** Open **Settings → About → Privacy** (or **Settings → Advanced**) and click **Delete logs**.
3. **Forget paired devices and PCs:** Click **Forget** on saved phones in **Devices** or trusted PCs in **Computers**, unpair the Companion on the PC or the phone, and click **Clear** on the Activity Timeline if desired.
4. **Open and remove all app data:** Click **Open data folder** in **Settings → About → Privacy** (or uninstall AnyLeap first), then delete:
   - `%APPDATA%\id.co.dak.anyleap`
   - `%LOCALAPPDATA%\id.co.dak.anyleap`
   - `%LOCALAPPDATA%\AnyLeap`
5. **Remove everything on the phone:** Uninstall the Companion. This also deletes its Money history.
6. **Remove saved user exports (if desired):** Delete `%USERPROFILE%\Downloads\AnyLeap` and `%USERPROFILE%\Videos\AnyLeap` (or your custom receive folder).

---

## 7. Children

AnyLeap is a general-purpose utility and is not directed at children under 13 (or the minimum digital consent age in your jurisdiction). Because AnyLeap has no accounts, cloud servers, or tracking, it does not knowingly collect personal information from children.

---

## 8. Changes to this policy

If AnyLeap's data handling changes, this `PRIVACY.md` file and the data inventory in [`docs/PRIVACY-AUDIT.md`](docs/PRIVACY-AUDIT.md) will be updated in the repository with a new *Last updated* date.

---

## 9. Legal note & principles

This policy is provided for transparency and **is not legal advice** for your own deployment or regulatory obligations. It is written to follow general data-protection principles—including Indonesia's Personal Data Protection Law (UU No. 27 Tahun 2022) and GDPR principles of purpose limitation, data minimisation, storage limitation, integrity/confidentiality, and user control—without claiming formal regulatory certification.

---

## 10. Contact

For privacy questions or requests, please open an issue in this repository's GitHub Issues:
- **Privacy & general questions:** <https://github.com/DarkTama/Anyleap/issues>
- **Security vulnerabilities (private reporting):** see [`SECURITY.md`](SECURITY.md)

For the engineering audit and exact `file:line` data inventory, see [`docs/PRIVACY-AUDIT.md`](docs/PRIVACY-AUDIT.md).
