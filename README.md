<p align="center">
  <img src="gambar/ikon.png" alt="Ikon RLYNO-Voice" width="128">
</p>

<h1 align="center">RLYNO-Voice</h1>

<p align="center">
  Penjernih rekaman suara dan video HP. Masukkan file yang penuh bising kipas, angin, jalanan,
  atau gema ruangan — keluar suara yang bersih dan jelas, dalam hitungan detik.
</p>

<p align="center">
  <a href="https://github.com/rlyno/rlyno-voice/releases/latest"><b>Unduh versi terbaru</b></a>
  &nbsp;·&nbsp; macOS Apple Silicon & Windows 64-bit &nbsp;·&nbsp; Gratis & open source
</p>

**Semuanya berjalan di komputer Anda.** Tanpa akun, tanpa unggah ke server, tanpa kuota internet.
RLYNO-Voice hanya menyentuh jaringan saat mengunduh mesin AI-nya dan memeriksa pembaruan.

<p align="center">
  <img src="gambar/01-utama-gelap.png" alt="Jendela utama RLYNO-Voice dalam mode gelap, menampilkan gelombang suara contoh" width="98%">
  <img src="gambar/02-utama-terang.png" alt="Jendela utama RLYNO-Voice dalam mode terang" width="49%">
  <img src="gambar/03-mesin-suara.png" alt="Dialog Mesin Penjernih Suara berisi mode Jernih Cepat dan Jernih Studio" width="49%">
</p>

## Unduh

**Cara tercepat — satu perintah.** Mengunduh versi terbaru, memasangnya, dan langsung membukanya,
tanpa langkah izin tambahan.

macOS (Apple Silicon), di **Terminal**:

```bash
curl -fsSL https://raw.githubusercontent.com/rlyno/rlyno-voice/main/scripts/install.sh | bash
```

Windows 10/11, di **PowerShell** / **Terminal**:

```powershell
irm https://raw.githubusercontent.com/rlyno/rlyno-voice/main/scripts/install.ps1 | iex
```

File yang diunduh lewat `curl` atau PowerShell tidak diberi tanda "dari internet", jadi Gatekeeper
dan SmartScreen tidak menahannya. Isi kedua skrip ada di [`scripts/`](scripts).

**Atau pasang manual — macOS (Apple Silicon — M1 ke atas)**

1. Unduh [`RLYNO-Voice-macOS.dmg`](https://github.com/rlyno/rlyno-voice/releases/latest/download/RLYNO-Voice-macOS.dmg).
2. Buka `.dmg`, lalu seret **RLYNO-Voice** ke folder **Applications**.
3. Buka **Terminal**, salin-tempel baris ini, lalu tekan Enter:

   ```bash
   xattr -rd com.apple.quarantine /Applications/RLYNO-Voice.app
   ```

4. Buka RLYNO-Voice.

Langkah 3 diperlukan karena aplikasi **belum dinotarisasi** Apple. Tidak mau menyentuh Terminal?
Lewati langkah itu, buka aplikasinya, lalu saat macOS menolak buka
**System Settings → Privacy & Security** dan tekan **Open Anyway**.

**Windows 10/11 (64-bit)**

1. Unduh [`RLYNO-Voice-Windows-setup.exe`](https://github.com/rlyno/rlyno-voice/releases/latest/download/RLYNO-Voice-Windows-setup.exe) (atau [`.msi`](https://github.com/rlyno/rlyno-voice/releases/latest/download/RLYNO-Voice-Windows.msi)).
2. Jalankan installernya. Kalau muncul layar biru **Windows protected your PC**, klik
   **More info → Run anyway** — installer belum ditandatangani sertifikat.

Mac Intel belum didukung, karena ONNX Runtime tidak menyediakan binary siap pakai untuknya.

## Yang bisa dilakukan

| | |
| --- | --- |
| **Jernih Cepat** | Membersihkan bising sekitar — kipas, AC, angin, jalanan — secara instan, ringan di laptop biasa (model 10 MB) |
| **Jernih Studio** | Menghapus bising sekaligus **gema ruangan**, supaya suara terdengar bulat seperti direkam di studio (model 90 MB) |
| **Tingkat Kejernihan** | Geser 0–100% dan dengarkan hasilnya langsung, tanpa menunggu proses ulang |
| **Bandingkan Asli (A/B)** | Satu tombol untuk berpindah antara suara asli dan hasil, tanpa jeda |
| **Banyak file sekaligus** | Tarik beberapa rekaman sekaligus ke jendela; semuanya diproses berurutan di Daftar Rekaman |
| **Rekaman HP & video** | Membaca MP4, MOV, 3GP, M4A/AAC, WAV, FLAC, MP3, OGG/Opus, dan AIFF — termasuk video dan pesan suara WhatsApp |
| **Simpan hasil** | Ekspor ke MP4/M4A (ringan untuk HP & WA), WAV, atau FLAC; bisa disimpan otomatis begitu selesai |
| **Ratakan kiri & kanan** | Menjadikan rekaman mono agar suara tidak hanya terdengar dari satu sisi |

Volume asli rekaman dipertahankan: suara diratakan ke level standar sebelum dibersihkan, lalu
dikembalikan ke kenyaringan semula, jadi hasilnya tidak tiba-tiba lebih pelan atau pecah.

### Rapikan

Tab **Rapikan** membuat potongan pertama dari rekaman mentah berbahasa Indonesia atau Inggris.

| | |
| --- | --- |
| **Jeda, "eee", dan pengulangan** | Jeda panjang, kata pengisi, kata yang terucap dua kali, dan kalimat yang diulang ditandai untuk dipotong. Pengambilan terakhir yang dipertahankan |
| **Semua bisa dibatalkan** | Klik potongan di transkrip untuk mengembalikannya, atau blok teks untuk memotong bagian lain. Potongan berwarna biru perlu Anda periksa |
| **Paham kata ulang** | "jalan-jalan" dan "orang orang" tidak dianggap salah ucap; "anu", "gitu", dan "kayak" hanya disarankan |
| **Simpan** | WAV, M4A, FLAC, atau timeline XML untuk Premiere Pro dan DaVinci Resolve. Berkas asli tidak pernah diubah |

Mesin transkripnya diunduh terpisah (574 MB) dan hanya kalau Anda memasangnya.

### Buat Suara (Mac Apple Silicon)

Tab **Buat Suara** mengubah naskah menjadi narasi, juga tanpa internet setelah mesinnya terpasang.

| | |
| --- | --- |
| **Suara dari prompt** | Pilih perempuan atau laki-laki, usia, gaya, dan karakter, lalu dengarkan contohnya. Pilihan bisa disimpan sebagai preset. Contoh itu menjadi acuan, jadi orangnya tetap sama di seluruh naskah |
| **Suara dari sampel** | Pakai rekaman 3–30 detik milik Anda, atau milik orang yang sudah mengizinkan |
| **Coba dulu** | Ketik teks apa saja untuk mendengar suara baru sebelum disimpan |
| **Timeline & ulangi** | Klik gelombang suara untuk pindah posisi. Setiap paragraf bisa diputar dan dibuat ulang sendiri |
| **Tempo & simpan** | Atur tempo 0,75–1,4× tanpa membuat ulang, lalu simpan ke WAV atau M4A |

Mesinnya diunduh terpisah (sekitar 3 GB) dan hanya kalau Anda memasangnya. Disarankan memori 16 GB.

Tampilan aplikasi tersedia dalam bahasa Indonesia dan Inggris, di **Pengaturan → Bahasa**.

## Mesin AI

RLYNO-Voice tidak menyertakan file model di dalam installer. Model diunduh dari sumber aslinya
saat pertama kali dipakai, atau lewat tombol **Unduhan**, lalu disimpan di komputer Anda.

| Mode | Model | Sumber unduhan |
| --- | --- | --- |
| Jernih Cepat | DPDFNet2 48 kHz HR | [k2-fsa/sherpa-onnx — speech-enhancement-models](https://github.com/k2-fsa/sherpa-onnx/releases/tag/speech-enhancement-models) |
| Jernih Studio | MossFormer2-SE 48K (ONNX) | [ipsilondev/MossFormer2-SE-48K-ONNX](https://huggingface.co/ipsilondev/MossFormer2-SE-48K-ONNX) |
| Rapikan | Whisper large-v3-turbo (GGML Q5, MIT), dijalankan oleh [whisper.cpp](https://github.com/ggml-org/whisper.cpp) (MIT) | [ggerganov/whisper.cpp](https://huggingface.co/ggerganov/whisper.cpp) |
| Buat Suara | VoxCPM2 (GGUF Q8, Apache-2.0), dijalankan oleh [audio.cpp](https://github.com/0xShug0/audio.cpp) (Apache-2.0) | [audio-cpp/audio.cpp-gguf](https://huggingface.co/audio-cpp/audio.cpp-gguf) dari [openbmb/VoxCPM2](https://huggingface.co/openbmb/VoxCPM2) |

Hak cipta model tetap milik penulis aslinya dan tunduk pada lisensinya masing-masing.

<details>
<summary><b>Cara kerjanya</b></summary>

<br>

- **Normalisasi kenyaringan EBU R128 (`-23 LUFS`)** sebelum inferensi, lalu dikembalikan dengan `1 / gain` sesudahnya.
- **Crossfade raised-cosine (overlap `0.4 s`)**, $w_{\text{in}}(t) = 0.5 - 0.5\cos(\pi t)$, untuk menyambung potongan audio panjang tanpa bunyi *click*.
- **Pengurangan residu di domain waktu**: estimasi *noise + reverb* $\hat{N} = X \cdot (1 - M)$ dikurangkan dari sinyal asli, sehingga slider kejernihan bisa mencampur *dry/wet* tanpa inferensi ulang.
- **Deteksi dual-mono**: file stereo dengan kanal identik (`L == R`) cukup diproses satu kali.
- Semua model berjalan di **48 kHz** lewat ONNX Runtime (`ort`) — CoreML di macOS, DirectML + CPU di Windows.

</details>

<details>
<summary><b>Membangun dari kode sumber</b></summary>

<br>

Prasyarat: **Node.js** `>= 20`, **Rust** `stable` (lewat `rustup`), **CMake**, dan kompilator C++ dengan
libclang (Xcode Command Line Tools di macOS; Visual Studio Build Tools dan LLVM di Windows) untuk whisper.cpp.
ONNX Runtime diunduh otomatis oleh crate `ort`.

```bash
npm install
npm run tauri dev     # mode pengembangan
npm run tauri build   # installer (.app/.dmg di macOS, .msi/.exe di Windows)
```

Rilis lintas OS dibangun otomatis oleh GitHub Actions
([`release-cross-platform.yml`](.github/workflows/release-cross-platform.yml)) setiap ada tag `v*`.

**CLI (`rlyno-voice-cli`)**

```bash
cargo run --release --manifest-path src-tauri/Cargo.toml --bin rlyno-voice-cli -- \
  --input noisy_voice.wav \
  --output enhanced_voice.wav \
  --mode fast \
  --strength 0.92 \
  --format wav \
  --bits 24
```

</details>

## Umpan balik

Laporan galat dan usulan lewat [Issues](https://github.com/rlyno/rlyno-voice/issues). Sertakan
sistem operasi, versi RLYNO-Voice, dan — kalau bisa — potongan rekaman yang hasilnya kurang bagus.

## Lisensi

Kode RLYNO-Voice dirilis di bawah [Lisensi MIT](LICENSE). Model AI yang diunduh saat dipakai
mengikuti lisensinya masing-masing (lihat bagian **Mesin AI** di atas).

© 2026 RLYNO
