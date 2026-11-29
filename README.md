# RLYNO-Voice — Penjernih Suara & Video HP Otomatis (macOS & Windows)

Aplikasi pemurni rekaman suara (*denoise* & *dereverb*) ringan lintas platform (**macOS** & **Windows**), dibangun dengan antarmuka ramah pengguna awam di atas **Tauri v2 + Rust DSP Engine + ONNX Runtime (`ort`)**.

## Fitur Utama

1. **Arsitektur DSP Setara Studio**
   - **Normalisasi Kenyaringan EBU R128 (`-23 LUFS`):** Menyetarakan level suara masuk sebelum inferensi neural dan mengembalikan kenyaringan asli secara presisi (`1 / gain`) agar suara tidak berubah volume atau terpotong (*clipping*).
   - **Crossfade Raised-Cosine (`0.4s` overlap):** Menggunakan kurva $w_{\text{in}}(t) = 0.5 - 0.5\cos(\pi t)$ untuk menggabungkan segmen audio panjang tanpa bunyi *click* atau pergeseran fase.
   - **Time-Domain Residual Noise Subtraction:** Mengestimasi spektrum *noise + reverb* $\hat{N} = X \cdot (1 - M)$ dan menguranginya dari sinyal asli di domain waktu sehingga harmonik vokal bersih tetap utuh 100%.
   - **Optimasi Dual-Mono Otomatis:** Mendeteksi file stereo yang memiliki kanal identik (`L == R`) dan hanya menjalankan inferensi satu kali (2x lebih cepat).

2. **Mesin AI Dual-Mode 48 kHz (100% Offline)**
   - **Fast 48 kHz HR (`DPDFNet2-48kHz-HR`, 10.1 MB):** Model *Dual-Path DeepFilterNet* resolusi tinggi 48 kHz yang sangat ringan dan instan di CPU laptop standar.
   - **Studio Dereverb & Denoise (`MossFormer2-SE-48K INT8`, 94.3 MB):** Model *Conformer-Hybrid* 48 kHz untuk menghapus pantulan gema ruangan (*room reverb*) dan kebisingan latar berat.

3. **Pratinjau A/B & Wet/Dry Real-Time (0 ms Latency)**
   - Menggeser slider **Kekuatan Pemurnian (0%–100%)** atau menekan **Bandingkan Asli (A/B)** langsung mencampur buffer *Dry* dan *Enhanced* menggunakan Web Audio API tanpa menjalankan ulang inferensi AI.

---

- **Dekode Rekaman HP & Studio:** Mendukung **MP4** (rekaman suara maupun video HP Android/iPhone/WhatsApp), **M4A/AAC**, **MOV**, **3GP**, **WAV**, **FLAC**, **MP3**, **OGG/Opus**, dan **AIFF**, dengan ekspor ke **WAV**, **FLAC**, atau **MP4 (AAC)**.

## Prasyarat Build

- **Node.js** `>= 20` & `npm`
- **Rust** `stable` (`rustup`)
- *Tidak memerlukan `cmake` atau Python!* ONNX Runtime diunduh otomatis melalui crate `ort` (`CoreML` di macOS, `DirectML` + `CPU SIMD` di Windows).

### Menjalankan Mode Pengembangan (macOS / Windows)

```bash
npm install
npm run tauri dev
```

### Membangun Installer Produksi Ringan (~12 MB)

```bash
# macOS (.app & .dmg) atau Windows (.msi & .exe NSIS)
npm run tauri build
```

Untuk kompilasi otomatis lintas OS (macOS Apple Silicon dan Windows x64), gunakan workflow GitHub Actions di `.github/workflows/release-cross-platform.yml`. Mac Intel (`x86_64-apple-darwin`) tidak didukung karena ONNX Runtime (`ort`) tidak menyediakan binary siap pakai untuk target tersebut.

### Penggunaan CLI (`rlyno-voice-cli`)

```bash
cargo run --release --manifest-path src-tauri/Cargo.toml --bin rlyno-voice-cli -- \
  --input noisy_voice.wav \
  --output enhanced_voice.wav \
  --mode fast \
  --strength 0.92 \
  --format wav \
  --bits 24
```

## Kredit Model Pihak Ketiga

RLYNO-Voice tidak menyertakan file model di repositori ini. Model diunduh dari sumber aslinya saat pertama kali dipakai dan tunduk pada lisensinya masing-masing:

| Mode | Model | Sumber unduhan |
|---|---|---|
| Jernih Cepat | DPDFNet2 48 kHz HR | [k2-fsa/sherpa-onnx — speech-enhancement-models](https://github.com/k2-fsa/sherpa-onnx/releases/tag/speech-enhancement-models) |
| Jernih Studio | MossFormer2-SE 48K (ONNX) | [ipsilondev/MossFormer2-SE-48K-ONNX](https://huggingface.co/ipsilondev/MossFormer2-SE-48K-ONNX) |

Hak cipta model tetap milik penulis aslinya.

## Lisensi

Kode RLYNO-Voice dirilis di bawah [Lisensi MIT](LICENSE). Model AI yang diunduh saat dipakai mengikuti lisensinya masing-masing (lihat bagian Kredit di atas).
