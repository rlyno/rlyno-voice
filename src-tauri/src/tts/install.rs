//! Unduhan opsional mesin suara (audio.cpp) dan model VoxCPM2. Versi dan SHA-256 dipatok.

use anyhow::{anyhow, Context, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub struct Asset {
    pub url: &'static str,
    pub sha256: &'static str,
    pub size: u64,
}

pub const ENGINE: Asset = Asset {
    url: "https://github.com/0xShug0/audio.cpp/releases/download/v0.9.9/audio-v0.9.9-bin-macos-arm64-metal.tar.gz",
    sha256: "bf02f66333e74a22cf30423e9780e4a00f6de9c61ca3236073895c3ef4098e25",
    size: 46_786_811,
};
pub const MODEL: Asset = Asset {
    url: "https://huggingface.co/audio-cpp/audio.cpp-gguf/resolve/b0cc520b36ebcf0434a97184224a670677379895/VoxCPM2-GGUF/voxcpm2-q8_0.gguf",
    sha256: "8df1faf274e1bdeedef1fd9ddd6aba6632536f66f2e080991d2352af35ceef72",
    size: 2_955_007_488,
};

pub const CANCELLED: &str = "Dibatalkan";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallStatus {
    /// Tersedia untuk komputer ini (sementara hanya Mac Apple Silicon).
    pub supported: bool,
    pub installed: bool,
    pub total_bytes: u64,
    /// Bagian yang sudah terunduh, untuk menawarkan "Lanjutkan".
    pub downloaded_bytes: u64,
}

pub const fn supported() -> bool {
    cfg!(all(target_os = "macos", target_arch = "aarch64"))
}

pub fn tts_dir() -> PathBuf {
    dirs::data_local_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("dev.rlyno.voice")
        .join("tts")
}

pub fn engine_dir() -> PathBuf {
    tts_dir().join("engine-v0.9.9")
}

pub fn server_path() -> PathBuf {
    engine_dir().join("audiocpp_server")
}

pub fn model_path() -> PathBuf {
    tts_dir().join("voxcpm2-q8_0.gguf")
}

fn part_path(dest: &Path) -> PathBuf {
    let mut name = dest.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

fn file_len(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn engine_installed() -> bool {
    server_path().is_file()
}

fn model_installed() -> bool {
    file_len(&model_path()) == MODEL.size
}

pub fn status() -> InstallStatus {
    let engine = if engine_installed() { ENGINE.size } else { 0 };
    let model = if model_installed() { MODEL.size } else { file_len(&part_path(&model_path())).min(MODEL.size) };
    InstallStatus {
        supported: supported(),
        installed: supported() && engine_installed() && model_installed(),
        total_bytes: ENGINE.size + MODEL.size,
        downloaded_bytes: engine + model,
    }
}

fn write_error(e: std::io::Error) -> anyhow::Error {
    if e.kind() == std::io::ErrorKind::StorageFull {
        anyhow!("Ruang penyimpanan tidak cukup. Mesin suara butuh sekitar 3 GB.")
    } else {
        anyhow!("Gagal menulis berkas unduhan: {e}")
    }
}

/// Mengunduh ke `<dest>.part`, melanjutkan bila sudah ada sebagian, lalu mencocokkan SHA-256.
pub fn download_verified(
    url: &str,
    sha256: &str,
    size: u64,
    dest: &Path,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(u64),
) -> Result<()> {
    let part = part_path(dest);
    let mut hasher = Sha256::new();
    let mut have = file_len(&part);
    if have > size {
        fs::remove_file(&part)?;
        have = 0;
    }
    let mut buf = vec![0u8; 256 * 1024];
    if have > 0 {
        let mut existing = File::open(&part)?;
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err(anyhow!(CANCELLED));
            }
            let n = existing.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        on_progress(have);
    }

    if have < size {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(20))
            .timeout_read(Duration::from_secs(30))
            .build();
        let mut request = agent.get(url);
        if have > 0 {
            request = request.set("Range", &format!("bytes={have}-"));
        }
        let response = request
            .call()
            .map_err(|e| anyhow!("Gagal mengunduh. Periksa koneksi internet, lalu coba lagi. ({e})"))?;
        if have > 0 && response.status() != 206 {
            // Server mengirim ulang dari awal.
            hasher = Sha256::new();
            have = 0;
        }
        let mut out = OpenOptions::new()
            .create(true)
            .write(true)
            .append(have > 0)
            .truncate(have == 0)
            .open(&part)
            .map_err(write_error)?;
        let mut reader = response.into_reader();
        let mut reported = have;
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err(anyhow!(CANCELLED));
            }
            let n = reader
                .read(&mut buf)
                .context("Unduhan terputus. Tekan Lanjutkan untuk meneruskan dari bagian terakhir.")?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).map_err(write_error)?;
            hasher.update(&buf[..n]);
            have += n as u64;
            if have > size {
                break;
            }
            if have - reported >= 2 * 1024 * 1024 || have == size {
                on_progress(have);
                reported = have;
            }
        }
        out.flush().map_err(write_error)?;
    }

    if have < size {
        return Err(anyhow!("Unduhan terputus. Tekan Lanjutkan untuk meneruskan dari bagian terakhir."));
    }
    let actual: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if have != size || !actual.eq_ignore_ascii_case(sha256) {
        let _ = fs::remove_file(&part);
        return Err(anyhow!("Berkas yang diunduh tidak cocok dengan versi resmi, jadi dihapus. Coba unduh lagi."));
    }
    fs::rename(&part, dest)?;
    Ok(())
}

pub fn install(cancel: &AtomicBool, mut on_progress: impl FnMut(u64, u64)) -> Result<()> {
    if !supported() {
        return Err(anyhow!("Buat Suara baru tersedia untuk Mac Apple Silicon."));
    }
    let total = ENGINE.size + MODEL.size;
    fs::create_dir_all(tts_dir()).map_err(write_error)?;
    if !engine_installed() {
        let archive = tts_dir().join("engine.tar.gz");
        download_verified(ENGINE.url, ENGINE.sha256, ENGINE.size, &archive, cancel, |d| on_progress(d, total))?;
        // Diekstrak ke folder sementara dulu, supaya mesin yang setengah jadi tidak dianggap terpasang.
        let staging = tts_dir().join("engine-staging");
        let _ = fs::remove_dir_all(&staging);
        fs::create_dir_all(&staging).map_err(write_error)?;
        let out = std::process::Command::new("/usr/bin/tar")
            .arg("-xzf")
            .arg(&archive)
            .arg("-C")
            .arg(&staging)
            .output()?;
        if !out.status.success() || !staging.join("audiocpp_server").is_file() {
            return Err(anyhow!("Gagal membuka paket mesin suara: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        let _ = fs::remove_dir_all(engine_dir());
        fs::rename(&staging, engine_dir())?;
        let _ = fs::remove_file(&archive);
    }
    if !model_installed() {
        download_verified(MODEL.url, MODEL.sha256, MODEL.size, &model_path(), cancel, |d| {
            on_progress(ENGINE.size + d, total)
        })?;
    }
    on_progress(total, total);
    Ok(())
}

/// Menghapus mesin dan model. Suara yang dibuat pengguna ada di folder lain dan tidak ikut terhapus.
pub fn uninstall() -> Result<()> {
    if tts_dir().exists() {
        fs::remove_dir_all(tts_dir())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    fn sha(data: &[u8]) -> String {
        Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Server HTTP kecil: melayani satu permintaan, menghormati Range, dan bisa memutus di tengah.
    fn serve(data: Vec<u8>, cut_after: Option<usize>) -> (String, std::thread::JoinHandle<Option<usize>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut range = None;
            for line in BufReader::new(stream.try_clone().unwrap()).lines() {
                let line = line.unwrap();
                if line.is_empty() {
                    break;
                }
                if let Some(v) = line.to_lowercase().strip_prefix("range: bytes=") {
                    range = v.trim_end_matches('-').parse::<usize>().ok();
                }
            }
            let body = &data[range.unwrap_or(0)..];
            let status = if range.is_some() { "206 Partial Content" } else { "200 OK" };
            write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
            let _ = stream.write_all(&body[..cut_after.unwrap_or(body.len())]);
            range
        });
        (url, handle)
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rlyno-tts-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("berkas.bin")
    }

    #[test]
    fn interrupted_download_resumes_and_verifies() {
        let data: Vec<u8> = (0..900_000u32).map(|i| (i % 251) as u8).collect();
        let dest = temp("resume");
        let no = AtomicBool::new(false);
        let (url, h) = serve(data.clone(), Some(300_000));
        assert!(download_verified(&url, &sha(&data), data.len() as u64, &dest, &no, |_| {}).is_err());
        h.join().unwrap();
        assert!(!dest.exists());
        let partial = file_len(&part_path(&dest));
        assert!(partial > 0);

        let (url, h) = serve(data.clone(), None);
        download_verified(&url, &sha(&data), data.len() as u64, &dest, &no, |_| {}).unwrap();
        assert_eq!(h.join().unwrap(), Some(partial as usize));
        assert_eq!(fs::read(&dest).unwrap(), data);
    }

    #[test]
    fn corrupt_download_is_rejected_and_removed() {
        let data = vec![7u8; 5_000];
        let dest = temp("corrupt");
        let (url, h) = serve(data.clone(), None);
        let err = download_verified(&url, &sha(b"lain"), 5_000, &dest, &AtomicBool::new(false), |_| {}).unwrap_err();
        h.join().unwrap();
        assert!(err.to_string().contains("tidak cocok"));
        assert!(!dest.exists() && !part_path(&dest).exists());
    }

    #[test]
    fn cancel_keeps_partial_file() {
        let dest = temp("cancel");
        fs::write(part_path(&dest), [1u8; 100]).unwrap();
        let err = download_verified("http://127.0.0.1:9/x", "x", 5_000, &dest, &AtomicBool::new(true), |_| {}).unwrap_err();
        assert_eq!(err.to_string(), CANCELLED);
        assert_eq!(file_len(&part_path(&dest)), 100);
    }

    /// Unduhan sungguhan ke folder aplikasi: `cargo test --lib real_install -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_install_completes() {
        install(&AtomicBool::new(false), |_, _| {}).unwrap();
        assert!(status().installed);
        assert!(!part_path(&model_path()).exists());
    }
}
