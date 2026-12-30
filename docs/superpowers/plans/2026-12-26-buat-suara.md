# Buat Suara — rencana pembangunan

**Tujuan:** tab "Buat Suara" di RLYNO-Voice: suara baru dari prompt atau sampel, lalu naskah menjadi audio.
**Rancangan:** `docs/superpowers/specs/2026-12-26-buat-suara-design.md`
**Arsitektur:** Rust menjalankan `audiocpp_server` (audio.cpp v0.9.9, VoxCPM2 Q8) sebagai proses anak di
127.0.0.1 dengan port acak. Frontend membuat naskah bagian demi bagian lewat perintah Tauri.
**Pelaksanaan:** dikerjakan langsung di satu sesi, tes lebih dulu untuk logika murni.

## Batasan umum

- Hanya macOS Apple Silicon; di sistem lain tab disembunyikan.
- Unduhan opsional, bisa dilanjutkan, SHA-256 dan revisi dipatok.
- Naskah tidak pernah dibuat langsung dari prompt; prompt hanya membuat contoh yang lalu dikunci.
- Suara dari sampel hanya bisa disimpan setelah izin dicentang (dicek juga di Rust).
- Tab Jernihkan tidak berubah. Tidak ada dependensi baru.

## Berkas

| Berkas | Tugas |
|---|---|
| `src-tauri/src/tts/text.rs` | `split_script`, `sanitize_input`, `sanitize_description` |
| `src-tauri/src/tts/post.rs` | `trim_edges`, `normalize_loudness`, `change_tempo`, `join_with_gap`, `decode_wav` |
| `src-tauri/src/tts/install.rs` | `status`, `install`, `uninstall`, `download_verified` |
| `src-tauri/src/tts/store.rs` | suara tersimpan dan contoh sementara |
| `src-tauri/src/tts/server.rs` | proses mesin, permintaan sintesis, pembatalan |
| `src-tauri/src/tts/mod.rs` | `TtsState` dan perintah `tts_*` |
| `src/voiceTab.ts`, `src/voice.css` | tampilan tab |
| `index.html`, `src/main.ts`, `src-tauri/src/lib.rs` | penyambungan seperlunya |

## Urutan

1. `text.rs` + `post.rs` beserta tes.
2. `install.rs` beserta tes unduhan dari server lokal (utuh, lanjut, rusak).
3. `store.rs` beserta tes (id berbahaya ditolak, izin wajib, simpan–baca–hapus).
4. `server.rs` + `mod.rs`, uji sungguhan dengan model.
5. Tampilan, lalu uji di aplikasi.

## Kasus yang wajib diuji

- Naskah diawali tanda kurung: harus dibacakan, bukan dianggap gaya bicara.
- Paragraf sangat panjang tanpa tanda baca: tetap terpecah, tidak ada kata hilang.
- Unduhan terputus: dilanjutkan; berkas rusak: ditolak dan dihapus.
- Dibatalkan saat membuat: mesin berhenti dan bisa dipakai lagi.
- Aplikasi ditutup: tidak ada proses mesin yang tertinggal.
