use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EngineMode {
    Fast,
    Studio,
}

impl EngineMode {
    pub fn id(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Studio => "studio",
        }
    }

    pub fn filename(self) -> &'static str {
        match self {
            Self::Fast => "dpdfnet2_48khz_hr.onnx",
            Self::Studio => "mossformer2_se_48k_int8.onnx",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Fast => "Jernih Cepat",
            Self::Studio => "Jernih Studio",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Fast => "Hapus suara berisik latar (angin, kipas, keramaian) secara cepat & ringan.",
            Self::Studio => {
                "Hapus berisik latar sekaligus gema ruangan agar suara terdengar dekat seperti di studio."
            }
        }
    }

    pub fn download_url(self) -> &'static str {
        match self {
            Self::Fast => {
                "https://github.com/k2-fsa/sherpa-onnx/releases/download/speech-enhancement-models/dpdfnet2_48khz_hr.onnx"
            }
            Self::Studio => {
                "https://huggingface.co/ipsilondev/MossFormer2-SE-48K-ONNX/resolve/main/model.onnx"
            }
        }
    }

    /// SHA-256 (hex) dari berkas model resmi. Unduhan yang tidak cocok ditolak, sehingga model
    /// yang diganti di sumbernya (atau dirusak di jalan) tidak pernah dimuat ke onnxruntime.
    pub fn expected_sha256(self) -> &'static str {
        match self {
            Self::Fast => "0b399f8a58dc4d70d8cd97541f5c39869406145193b957d00a03b66070944928",
            Self::Studio => "2f98c2b3d16cd30f9367181a4328a813a5455121267138836f25218467957b54",
        }
    }

    pub fn approx_size_bytes(self) -> u64 {
        match self {
            Self::Fast => 10_602_000,
            Self::Studio => 94_268_636,
        }
    }

    pub fn min_valid_bytes(self) -> u64 {
        match self {
            Self::Fast => 8_000_000,
            Self::Studio => 85_000_000,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelStatusInfo {
    pub mode: EngineMode,
    pub name: String,
    pub description: String,
    pub installed: bool,
    pub size_bytes: u64,
    pub local_path: Option<String>,
}

pub fn app_models_dir() -> PathBuf {
    let base = dirs::data_local_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("dev.rlyno.voice").join("models")
}

pub fn candidate_model_paths(mode: EngineMode) -> Vec<PathBuf> {
    let fname = mode.filename();
    let mut candidates = Vec::new();

    // Folder kerja hanya dipakai saat pengembangan: di build rilis, menjalankan aplikasi dari
    // folder asing tidak boleh membuat aplikasi memuat model yang ditaruh di sana.
    #[cfg(debug_assertions)]
    {
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd.join("models").join(fname));
            if let Some(parent) = cwd.parent() {
                candidates.push(parent.join("models").join(fname));
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("models").join(fname));
            candidates.push(dir.join("../Resources/models").join(fname));
        }
    }
    if let Some(base) = dirs::data_local_dir().or_else(dirs::home_dir) {
        candidates.push(base.join("dev.rlyno.voice").join("models").join(fname));
    }
    candidates
}

pub fn find_installed_model(mode: EngineMode) -> Option<PathBuf> {
    for path in candidate_model_paths(mode) {
        if let Ok(meta) = fs::metadata(&path) {
            if meta.is_file() && meta.len() >= mode.min_valid_bytes() {
                return Some(path);
            }
        }
    }
    None
}

pub fn list_models_status() -> Vec<ModelStatusInfo> {
    [EngineMode::Fast, EngineMode::Studio]
        .into_iter()
        .map(|mode| {
            let found = find_installed_model(mode);
            let actual_size = found
                .as_ref()
                .and_then(|p| fs::metadata(p).ok().map(|m| m.len()))
                .unwrap_or_else(|| mode.approx_size_bytes());
            ModelStatusInfo {
                mode,
                name: mode.display_name().to_string(),
                description: mode.description().to_string(),
                installed: found.is_some(),
                size_bytes: actual_size,
                local_path: found.map(|p| p.to_string_lossy().into_owned()),
            }
        })
        .collect()
}

pub fn ensure_model_downloaded<F>(mode: EngineMode, mut on_progress: F) -> Result<PathBuf>
where
    F: FnMut(u64, u64),
{
    if let Some(existing) = find_installed_model(mode) {
        if let Ok(meta) = fs::metadata(&existing) {
            on_progress(meta.len(), meta.len());
        }
        return Ok(existing);
    }

    let dest_dir = app_models_dir();
    fs::create_dir_all(&dest_dir)
        .with_context(|| format!("Gagal membuat direktori model: {}", dest_dir.display()))?;

    let dest_path = dest_dir.join(mode.filename());
    let part_path = dest_dir.join(format!("{}.part", mode.filename()));

    let resp = ureq::get(mode.download_url())
        .call()
        .map_err(|e| anyhow!("Gagal mengunduh model {}: {e}", mode.display_name()))?;

    let total_bytes = resp
        .header("Content-Length")
        .and_then(|h| h.parse::<u64>().ok())
        .unwrap_or_else(|| mode.approx_size_bytes());

    let mut reader = resp.into_reader();
    let mut out = File::create(&part_path)
        .with_context(|| format!("Gagal menulis berkas sementara: {}", part_path.display()))?;

    let mut hasher = Sha256::new();
    let mut downloaded = 0u64;
    let mut buf = vec![0u8; 64 * 1024];
    let mut last_emit = 0u64;

    loop {
        let n = reader
            .read(&mut buf)
            .context("Terputus saat mengunduh model ONNX")?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        hasher.update(&buf[..n]);
        downloaded += n as u64;
        if downloaded - last_emit >= 256 * 1024 || downloaded >= total_bytes {
            on_progress(downloaded, total_bytes.max(downloaded));
            last_emit = downloaded;
        }
    }
    out.flush()?;
    drop(out);

    if downloaded < mode.min_valid_bytes() {
        let _ = fs::remove_file(&part_path);
        return Err(anyhow!(
            "Ukuran unduhan model tidak lengkap ({downloaded} byte)"
        ));
    }

    let expected = mode.expected_sha256();
    if !expected.is_empty() {
        let actual: String = hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if !actual.eq_ignore_ascii_case(expected) {
            let _ = fs::remove_file(&part_path);
            return Err(anyhow!(
                "Model {} yang diunduh tidak cocok dengan versi resmi (SHA-256 berbeda)",
                mode.display_name()
            ));
        }
    }

    fs::rename(&part_path, &dest_path)?;
    on_progress(downloaded, downloaded);
    Ok(dest_path)
}
