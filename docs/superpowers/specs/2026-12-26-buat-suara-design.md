# Rancangan: tab "Buat Suara" di RLYNO-Voice

Status: arah dan rancangan disetujui 26 Desember 2026; pilihan mesin menunggu hasil dengar.

## Tujuan

Menambah pembuat voice over ke RLYNO-Voice: tulis naskah, pilih suara, simpan audionya. Suara baru
dibuat dari prompt atau dari sampel rekaman, seperti di vid-cr Studio, tanpa membuka Studio.

## Cakupan

- Dua tab: **Jernihkan** (tidak berubah) dan **Buat Suara**.
- **Dari prompt:** tulis deskripsi, dengarkan contoh, simpan. Contoh yang disimpan menjadi acuan
  kloning, supaya suaranya tetap sama di semua naskah.
- **Dari sampel:** rekaman pendek (maks. 30 detik) dijernihkan dengan mesin yang sudah ada.
  Pengguna wajib mencentang bahwa ia berhak memakai suara itu. Transkrip opsional.
- Naskah panjang dipecah per paragraf; tiap bagian bisa diputar dan diulang sendiri.
- Tempo bicara, bahasa Indonesia dan Inggris, simpan sebagai WAV atau M4A.
- Mesin dan model diunduh lewat dialog Unduhan yang ada, opsional, bisa dilanjutkan bila terputus,
  dan dicek SHA-256-nya. Setelah itu semua berjalan offline.

**Tambahan setelah versi pertama dicoba (26 Desember 2026):**

- Prompt disusun dari pilihan (perempuan/laki-laki, usia, gaya, karakter) plus teks bebas, dan
  bisa disimpan sebagai preset di komputer pengguna.
- Suara baru, dari prompt atau sampel, bisa dicoba dengan teks bebas sebelum disimpan. Mencoba
  sampel juga butuh pernyataan izin.
- Contoh, uji teks, dan hasil memakai pemutar dengan gelombang; hasil punya penanda tiap bagian.
- Pengaturan pindah ke dialog dari tombol kiri bawah; bilah kiri bisa diciutkan menjadi ikon.
- Tampilan memakai Material 3 (`src/tokens.css`: peran warna dari teal merek, bentuk, huruf). Bilah kiri
  hanya navigasi dan satu-satunya permukaan kaca. Isi halaman berupa bento padat: pekerjaan di kiri;
  pilihan (mode, kejernihan, format, daftar suara, tempo) di kolom kanan.
- Tombol putar menunjukkan keadaan lewat bentuk: lingkaran saat jeda, kotak membulat saat memutar.
- Model yang siap dipakai ditandai centang, yang belum ditandai ikon unduh dan ukurannya.
- Antarmuka Indonesia dan Inggris. Teks Indonesia adalah kuncinya (`src/en.ts`), termasuk untuk
  pesan dari Rust; teks tanpa terjemahan tampil dalam bahasa Indonesia.

**Belum termasuk:** SRT, kamus pengucapan, impor suara dari Studio.
**Tidak boleh terjadi:** pengguna yang hanya butuh Jernihkan dipaksa mengunduh ~3 GB.

## Batasan

- Rilis Mac dulu (Apple Silicon). Di Windows tab disembunyikan sampai diuji di PC Windows.
- Model memakai ±4–5 GB memori saat aktif: satu pekerjaan sekaligus, mesin dimatikan saat
  menganggur dan saat aplikasi ditutup.
- Port mesin dipilih otomatis di 127.0.0.1, tidak memakai 5178 milik Studio.

## Pilihan mesin

Semua memakai VoxCPM2 (Apache-2.0). Diuji di M1 Pro 16 GB, 8 kalimat, satu percobaan per kalimat.

| | Studio (MLX, Python) | audio.cpp v0.9.9 | llama.cpp b13712 |
|---|---|---|---|
| Unduhan | model ±3,1 GB + Python ±0,7 GB | 47 MB + 2,96 GB | 18 MB + 3,57 GB |
| RTF (di bawah 1 = lebih cepat dari durasi) | 0,98–1,76 (panggilan pertama 3,39) | 0,90–1,29 | 0,95–1,27 |
| Kemiripan rata-rata ke sampel (5 klip) | 0,943 | 0,926 dengan transkrip; 0,911 tanpa | 0,915 |
| Kata berbeda menurut Whisper | 2 klip | 0 klip | 1 klip |
| Kloning dengan transkrip | ya | ya | belum didukung |

**Rekomendasi: audio.cpp.** Tanpa Python, satu berkas model, mendukung transkrip, dan mengulang
otomatis hasil yang buruk. llama.cpp menjadi cadangan. Python tidak dipilih karena menambah unduhan
dan butuh paket lain untuk Windows.

Selisih angkanya kecil dan sampelnya sedikit, jadi keputusan akhir memakai telinga.

## Suara dari prompt harus dikunci

Prompt saja menghasilkan orang yang berbeda di tiap pembuatan. Diuji dengan audio.cpp, prompt wanita:

| | Kemiripan terendah antar paragraf |
|---|---|
| Prompt diulang di tiap paragraf (3 paragraf) | 0,785 |
| Contoh pertama dikunci sebagai acuan + transkripnya (5 paragraf) | 0,925 |

Aturan: naskah **tidak pernah** dibuat langsung dari prompt. Prompt hanya membuat contoh; setelah
pengguna menyimpannya, contoh itu dan transkripnya menjadi acuan untuk semua naskah.

## Belum terbukti

- Kecepatan dan kestabilan di Windows (paket CPU dan Vulkan tersedia, belum dijalankan).
- Naskah lebih panjang dari lima paragraf.
- Mac dengan memori 8 GB.
- Mesin yang diunduh aplikasi harus lolos Gatekeeper; diuji di awal pembangunan.

## Diserahkan ke pembuat

Tata letak rinci mengikuti gaya RLYNO-Voice sekarang; format penyimpanan suara dan riwayat naskah.
