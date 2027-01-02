<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/brand/anyleap-horizontal-reversed.svg" />
  <source media="(prefers-color-scheme: light)" srcset="assets/brand/anyleap-horizontal.svg" />
  <img alt="AnyLeap" src="assets/brand/anyleap-horizontal-reversed.svg" height="64" />
</picture>

<h3>Satu meja. Semua layar. Tanpa cloud.</h3>

<p>Kendalikan ponsel Android, alirkan layar, kamera, dan suaranya, serta geser satu mouse &amp; keyboard melintasi PC Windows — langsung di jaringan lokal Anda.</p>

[![Rilis Terbaru](https://img.shields.io/github/v/release/DarkTama/Anyleap?color=D8B46A&labelColor=1B1E2E&style=flat-square)](https://github.com/DarkTama/Anyleap/releases/latest)
[![Windows](https://img.shields.io/badge/Windows-10%20%2F%2011-D8B46A?labelColor=1B1E2E&style=flat-square)](https://github.com/DarkTama/Anyleap/releases/latest)
[![Android](https://img.shields.io/badge/Android-10%2B-A9822F?labelColor=1B1E2E&style=flat-square)](https://github.com/DarkTama/Anyleap/releases/latest)
[![Lisensi: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-A9822F?labelColor=1B1E2E&style=flat-square)](LICENSE)

[**Unduh Rilis Terbaru**](https://github.com/DarkTama/Anyleap/releases/latest) · [English](README.md) · **Bahasa Indonesia**

</div>

---

## Apa yang Bisa Dilakukan AnyLeap

### Ponsel Anda, di Meja Kerja
- **Phone Mirror & Desktop Flex** — Mirror layar ponsel dengan latensi rendah atau buka **Desktop Flex**, layar kedua yang bebas diubah ukurannya dengan **AnyFlex** (launcher bawaan lengkap dengan wallpaper khusus, taskbar pengalih aplikasi, dan monitor **Phone load**). Berjalan nirkabel tanpa `adb` di PC begitu Companion & Phone Helper aktif.
- **Audio Dua Arah & Mikrofon** — Putar suara ponsel di PC (**Mirror**, **Show screen**, atau **Audio only**), pakai ponsel sebagai **mikrofon PC**, atau kirim **suara PC ke ponsel** (dengan opsi output audio Windows tersendiri lewat Synchronous Audio Router).
- **Camera Studio** — Jadikan ponsel sebagai webcam virtual Windows 11 bawaan (**AnyLeap Camera**) dengan kontrol zoom, lampu kilat, rotasi, dan framing.

### Phone Hub Privat
- **Notifikasi & Balas Cepat** — Baca, saring, hapus, dan balas pesan ponsel langsung dari desktop.
- **Money** — Catat pengeluaran dan pemasukan dari notifikasi bank/e-wallet pilihan Anda plus transaksi tunai manual — terenkripsi di perangkat Anda dan tersinkron lokal.
- **Galeri, Clipboard & File** — Telusuri dan simpan foto/video, seret file ke jendela Mirror/Flex, kirim lewat menu Share Android, dan sinkronisasi clipboard otomatis.

### Satu Mouse & Keyboard Lintas PC
- **Multi-PC KVM yang Mulus** — Susun beberapa PC Windows dalam tata letak monitor 2D ukuran asli, lalu geser kursor melewati tepi layar (`Scroll Lock`, `Pause`, atau `Ctrl+Alt+Esc` untuk melepas).
- **Continuity Bawaan** — Clipboard teks & gambar antar-PC, transfer file, Audio Bridge dengan tombol media, sinkronisasi lock/sleep, dan **Open on Linked PC**.

---

## Kenapa AnyLeap?

| | |
|---|---|
| **100% Lokal-First** | Berjalan langsung lewat USB atau Wi-Fi lokal Anda — tanpa akun, tanpa server cloud, tanpa relay. |
| **Terenkripsi End-to-End** | TLS 1.3 & QUIC dengan certificate pinning antarperangkat yang dipasangkan lewat QR/PIN sekali pakai. |
| **Ponsel Pemegang Kendali** | Notifikasi, Money, Foto, kontrol layar, suara, dan mikrofon diatur per PC dan ditegakkan langsung di ponsel. |
| **Terbuka & Transparan** | Lisensi Apache-2.0, dibuild terbuka lewat GitHub Actions, nol analitik atau telemetri. |

---

## Mulai Cepat

1. **Pasang AnyLeap** — Unduh **`AnyLeap_<version>_x64-setup.exe`** (atau arsip portable ZIP) dari [**GitHub Releases**](https://github.com/DarkTama/Anyleap/releases/latest).
2. **Hubungkan Ponsel** — Colok lewat USB (atau pasangkan lewat Wi-Fi), lalu klik **Install on phone** untuk memasang **Android Companion** dan pairing dengan kode QR atau PIN.
3. **Tautkan PC Lain *(opsional)*** — Di PC kedua, aktifkan **Allow other PCs to control this PC** di tab **Computers**, klik **Link** di Main PC, lalu masukkan kode 6 digit.

> **Catatan beta:** AnyLeap saat ini mengutamakan Windows (macOS Apple Silicon direncanakan di [SPEC-36](docs/specs/SPEC-36-macos-apple-silicon-kvm.md)). Installer Windows belum ditandatangani Authenticode, jadi SmartScreen mungkin muncul saat pertama kali (*More info → Run anyway*).

---

<details>
<summary><strong>Kebutuhan, Keamanan &amp; Pengembangan</strong></summary>

### Kebutuhan
- **PC:** Windows 10 atau Windows 11 (x64) dengan Microsoft Edge WebView2 Runtime.
- **Ponsel:** Android 10+ (`arm64-v8a`); **Android 11+** untuk Phone Helper dan suara ponsel di PC.
- **Jaringan Lokal:** Perangkat di LAN yang sama (QUIC UDP 4177 / 4181, discovery UDP 4179, direct helper TLS 1.3 TCP).

### Privasi & Keamanan
- Detail lengkap tersedia di [PRIVACY.md](PRIVACY.md), [SECURITY.md](SECURITY.md), dan [docs/PRIVACY-AUDIT.md](docs/PRIVACY-AUDIT.md).
- Riwayat dan Money tersimpan di PC dilindungi Windows DPAPI; kunci di ponsel memakai Android Keystore dan tidak ikut backup Android.

### Build dari Kode Sumber (Windows)
Membutuhkan **Rust** (`stable-msvc`), **Visual Studio Build Tools** (*Desktop development with C++*), **Node.js** LTS, dan **WebView2 Runtime**:
```bash
npm install          # memasang dependensi dan mengambil binary adb + scrcpy yang dipin
npm run tauri dev    # menjalankan Vite + Tauri dalam mode pengembangan
```
Lihat [CONTRIBUTING.md](CONTRIBUTING.md) dan [AGENTS.md](AGENTS.md) untuk arsitektur, alur PR, dan gerbang kualitas (`npm test`, `cargo fmt`, `cargo clippy -D warnings`, `cargo check`, `npm run build`).

</details>

## Lisensi

Apache-2.0 — lihat [LICENSE](LICENSE) dan [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
