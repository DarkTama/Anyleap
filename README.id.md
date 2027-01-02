<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/brand/anyleap-horizontal-reversed.svg" />
  <source media="(prefers-color-scheme: light)" srcset="assets/brand/anyleap-horizontal.svg" />
  <img alt="AnyLeap" src="assets/brand/anyleap-horizontal-reversed.svg" height="56" />
</picture>

<p><strong>Mirroring Android lokal-first, alat pendamping ponsel, dan Mouse &amp; Keyboard Bersama untuk PC Windows.</strong></p>

[![Latest Release](https://img.shields.io/github/v/release/DarkTama/Anyleap?color=D8B46A&labelColor=1B1E2E)](https://github.com/DarkTama/Anyleap/releases/latest)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-A9822F?labelColor=1B1E2E)](LICENSE)

[English](README.md) · **Bahasa Indonesia**

</div>

AnyLeap menghubungkan ponsel Android dan PC Windows Anda lewat USB atau Wi-Fi lokal dalam satu stasiun kerja desktop. Mirror dan kendalikan ponsel, baca notifikasi, pesan, dan Money, gunakan kamera, suara, dan mikrofonnya, lalu geser satu mouse dan keyboard fisik melintasi beberapa PC Windows. Semuanya berjalan langsung antarperangkat Anda — lokal-first, terenkripsi, tanpa akun cloud atau relay.

> **Status:** AnyLeap masih **beta** dan **mengutamakan Windows**. Build macOS Apple Silicon sedang direncanakan ([SPEC-36](docs/specs/SPEC-36-macos-apple-silicon-kvm.md)); Linux belum didukung. Installer Windows belum ditandatangani Authenticode, jadi SmartScreen bisa memberi peringatan saat pertama dibuka. Shared Mouse & Keyboard memakai low-level input hook dan injeksi input, sehingga sebagian antivirus mungkin menandainya; build resmi berasal langsung dari GitHub Actions dan kode sumbernya terbuka.

## Fitur

### Mirroring & Flex Ponsel
- **Phone Mirror** — mirror portrait 1:1 dengan latensi rendah, gulir roda sebagai swipe, keyboard, clipboard, dan seret file; tanpa aplikasi apa pun di ponsel.
- **Desktop Flex** — layar kedua di virtual display milik ponsel dengan aplikasi multi-jendela, skala DPI, dan keyboard ponsel. **AnyFlex**, launcher bawaan Companion, menggantikan jendela abu-abu dengan jam, favorit, daftar aplikasi, dan pencarian; wallpaper khusus opsional (photo picker, salinan bersih metadata), taskbar dengan pengalih aplikasi dan **Phone load** (CPU, memori, baterai, panas), aplikasi khusus portrait dipaksa memenuhi layar, serta **Keep Flex on when the phone is locked**.
- **Mirror & Flex tanpa `adb` di PC** — dengan phone helper dan **May control this phone**, keduanya terbuka lewat tautan Companion: pengaturan ukuran/bitrate/keep-awake/show-touches/screen-off/full-screen untuk Mirror, screen-off untuk Flex, screenshot dari PC, rekaman WebM dan seret file, sinkron clipboard ponsel otomatis, **End call**, serta jendela helper yang aktif tampil berjalan dengan tombol **Stop**.
- **Pemasangan USB & Nirkabel** — colok lewat USB, atau pasangkan nirkabel dengan kode QR atau kode 6 digit; perangkat tersimpan tersambung lagi otomatis lewat mDNS.

### Audio & Kamera
- **Camera Studio** — webcam virtual Windows 11 bawaan (**AnyLeap Camera**) dengan pratinjau 16:9, ambil foto, jeda, framing Fill/Fit, mirror, rotasi, zoom, torch, dan resolusi/FPS per perangkat; lewat debugging USB/Wi-Fi atau lewat Companion tanpa debugging.
- **Suara ponsel di PC** — di Mirror, Show screen, dan Audio only; tanpa debugging berjalan lewat Companion (Android 11+) dan mengikuti pengaturan **Audio buffer** milik Mirror.
- **Mikrofon ponsel di PC** — kirim mikrofon ponsel lewat Companion tanpa debugging dan tanpa helper, ke output Windows pilihan atau virtual audio cable yang bisa dipakai aplikasi lain sebagai mikrofon.
- **Suara PC di ponsel** — putar suara PC ini di ponsel yang dipasangkan lewat Companion; ponsel bertanya sekali per PC, dan speaker PC tetap senyap kecuali **Also play on this PC** aktif.
- **Windows virtual output device** *(opsional)* — dengan Synchronous Audio Router (MIT, ber-tanda tangan WHCP) terpasang, suara PC di ponsel mendapat perangkat pemutar Windows khusus bernama ponsel, dan PC Linked bisa menambahkan Main PC sebagai output device untuk audio bridge; **Also play on this PC** memutar ulang dengan jeda 110 ms yang tersinkron.

### Phone Hub & Companion
- **Overview** — baterai, penyimpanan, RAM, sinyal, status layar, dan aksi cepat.
- **Messages** — balas dari PC lewat aplikasi chat ponsel; hanya disimpan di memori dan dibersihkan saat terputus.
- **Notifications** — kartu Hari ini/Kemarin/Lebih lama, pencarian, chip filter, bisu per aplikasi, **Dismiss on phone**, dan riwayat terenkripsi opsional.
- **Money** — perkiraan pengeluaran dan pemasukan dari notifikasi aplikasi yang Anda pilih; terenkripsi di ponsel dan PC, tersinkron dua arah, transaksi tunai manual.
- **Gallery & Share Sheet** — telusuri dan simpan foto serta video ponsel; **Send to PC** dan tile Quick Settings untuk clipboard.
- **Apps & pin** — buka aplikasi ponsel di Mirror atau Flex; aplikasi yang dipin per perangkat tetap di atas.
- **Berbagi per PC** — Notifications, Money, dan Photos diatur nyala/mati per PC di ponsel, dan satu klik **Install on phone** memasang Companion dari PC.

### Mouse & Keyboard Bersama
- **Peran Main PC / Linked PC** — Main PC membagikan mouse dan keyboard fisiknya; Linked PC ikut lewat **Allow other PCs to control this PC**.
- **Tautan QUIC terenkripsi** — QUIC dengan autentikasi timbal balik di UDP 4177, kode pairing 6 digit, dan fingerprint sertifikat yang dipin.
- **Tata letak 2D ukuran asli** — monitor digambar sesuai ukuran aslinya; tempatkan Linked PC di tepi layar mana pun, atur dead zone, dan lepaskan kapan saja dengan `Scroll Lock`, `Pause`, atau `Ctrl+Alt+Esc`.
- **Tata letak tersimpan & tautan otomatis** — posisi diingat per PC dan susunan monitor; **Link automatically** menyambung lagi saat PC itu muncul di jaringan.
- **Continuity** — clipboard dan file antar-PC (prefetch hingga 100 MB), Audio Bridge dengan tombol media, session sync, **Open on Linked PC**, dan sinkronisasi pointer opsional.

## Kebutuhan

- **PC:** Windows 10 atau Windows 11 (x64) dengan Microsoft Edge WebView2 Runtime (sudah terpasang di Windows 11 dan sebagian besar Windows 10).
- **Ponsel:** Android 10 atau lebih baru, ARM 64-bit (`arm64-v8a`). **Android 11+** diperlukan untuk phone helper dan untuk suara ponsel di PC.
- **Mirroring lewat debugging:** USB debugging aktif untuk Mirror dan Flex; pemasangan nirkabel QR/kode dan audio forwarding paling baik di Android 11+.
- **Mouse & Keyboard Bersama:** dua PC Windows yang menjalankan AnyLeap di jaringan lokal yang sama (UDP 4177 untuk QUIC, UDP 4179 untuk penemuan).

## Pemasangan

Unduh build terbaru dari [**GitHub Releases**](https://github.com/DarkTama/Anyleap/releases):

- **`AnyLeap_<version>_x64-setup.exe`** — installer Windows.
- **`AnyLeap-<version>-portable-win64.zip`** — arsip portable (ekstrak lalu jalankan `anyleap.exe`).
- **`AnyLeap-Companion-<version>.apk`** — aplikasi Android Companion. Build Windows sudah menyertakannya dan bisa memasangnya untuk Anda.

> Build belum ditandatangani Authenticode, jadi Windows SmartScreen bisa memberi peringatan saat pertama dibuka (*More info → Run anyway*).

## Mulai Cepat

### Mirror ponsel
1. Aktifkan **USB debugging** di *Developer options*, atau **Wireless debugging** untuk memasangkan lewat kode QR atau kode 6 digit.
2. Pilih ponsel Anda di **Devices** lalu klik **Start Mirror** atau **Start Flex**.

### Hubungkan Companion
1. Saat ponsel terhubung lewat debugging, klik **Install on phone** di kartu Companion, atau buka APK-nya di ponsel.
2. Buka aplikasinya dan beri izin yang diminta.
3. Di PC, buka **Pair Device → Phone**. Pindai kode QR atau masukkan PIN di ponsel, lalu pilih apa yang diterima PC ini: Notifications, Money, dan Photos.

### Tautkan dua PC
1. Di **Linked PC**, buka **Computers** dan aktifkan **Allow other PCs to control this PC**.
2. Di **Main PC**, pilih PC yang ditemukan lalu klik **Link**, kemudian masukkan **Pairing code** 6 digit yang tampil di Linked PC (hanya untuk tautan pertama).
3. Atur Linked PC di tata letak 2D dan gerakkan kursor melewati tepi layar bersama.

## Privasi & Keamanan

- **Tanpa akun, cloud, atau pelacakan:** nol analitik, telemetri, atau unggahan crash; satu-satunya permintaan internet eksternal adalah cek pembaruan opsional ke GitHub. Lihat [PRIVACY.md](PRIVACY.md) dan [docs/PRIVACY-AUDIT.md](docs/PRIVACY-AUDIT.md).
- **Hanya jaringan lokal:** ADB lewat USB atau Wi-Fi lokal, tautan Companion, dan Mouse & Keyboard Bersama semuanya berjalan langsung antarperangkat tanpa server cloud atau relay.
- **Transport terenkripsi:** input, clipboard, file, dan audio antar-PC memakai TLS 1.3 / QUIC dengan autentikasi timbal balik (`anyleap-kvm/1`); Companion memakai tautan berpinning sendiri (`anyleap-phone/1`), sementara Mirror, Flex, dan Audio only lewat phone helper mengalirkan media serta input langsung dari helper melalui TLS 1.3 dengan certificate pinning dan token sekali pakai.
- **Ponsel yang memutuskan:** Notifications, Money, Photos, pemutaran suara, dan penggunaan mikrofon diatur per PC di ponsel dan ditegakkan di sana. Data Money tetap terenkripsi di ponsel dan tidak ikut backup Android.
- **Data lokal terenkripsi:** riwayat notifikasi dan Money yang tersimpan di PC dilindungi Windows DPAPI untuk akun pengguna Anda dan tidak pernah dikirim ke PC lain.
- **Pairing & kepercayaan:** peer yang belum dikenal hanya bisa mengirim permintaan pairing dengan kode 6 digit sekali pakai; fingerprint tepercaya disimpan lokal dan bisa dihapus dengan **Forget**. Log diagnostik opsional menyamarkan judul, nama file, dan path pengguna, disimpan paling lama 7 hari, dan bisa dihapus kapan saja.

## Pengembangan

### Prasyarat (Windows)
- **Rust** (toolchain `stable-msvc`)
- **Visual Studio Build Tools** dengan *Desktop development with C++*
- **Node.js** LTS
- **WebView2 Runtime**

### Jalankan secara lokal
```bash
npm install          # memasang dependensi dan mengambil binary adb + scrcpy yang dipin
npm run tauri dev    # menjalankan Vite + Tauri dalam mode pengembangan
```

### Gerbang kualitas
Semua pemeriksaan harus lulus sebelum commit:
```bash
npm test
cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets --locked -- -D warnings
cargo check --manifest-path src-tauri/Cargo.toml
npm run build
```

## Kontribusi

Lihat [CONTRIBUTING.md](CONTRIBUTING.md) untuk pengaturan pengembangan dan arsitektur, serta [AGENTS.md](AGENTS.md) untuk alur pull request, format commit, aturan sinkronisasi dokumentasi, dan gerbang kualitas.

## Lisensi

Apache-2.0 — lihat [LICENSE](LICENSE). Komponen pihak ketiga yang disertakan (`scrcpy`, Android platform-tools, dan font Plus Jakarta Sans di `assets/brand/fonts/`) diatribusikan di [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) dan [assets/brand/fonts/OFL.txt](assets/brand/fonts/OFL.txt).
