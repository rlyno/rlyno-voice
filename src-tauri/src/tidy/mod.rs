//! Rapikan: potongan pertama dari rekaman mentah. Setiap potongan hanya usulan yang bisa dibatalkan;
//! berkas asli tidak pernah diubah.

pub mod detect;
pub mod timeline;
pub mod transcribe;

use crate::audio_io::{decode_audio_file, encode_wav_to_bytes, write_audio_file, BitDepth, DecodedAudio, OutputFormat};
use crate::dsp::{compute_waveform_peaks, resample_channel};
use anyhow::{anyhow, Result};
use detect::{detect, Activity, Cut, Options, Word, RATE};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{ipc::Response, AppHandle, Emitter, State};
use transcribe::ModelStatus;

const WAVE_POINTS: usize = 1200;
const PREVIEW_RATE: u32 = 24_000;

struct Session {
    path: PathBuf,
    audio: DecodedAudio,
    activity: Activity,
    words: Vec<Word>,
}

#[derive(Default)]
pub struct Inner {
    session: Mutex<Option<Arc<Session>>>,
    /// Satu pekerjaan berat sekaligus: unduhan atau transkrip.
    busy: AtomicBool,
    cancel: AtomicBool,
}

#[derive(Default)]
pub struct TidyState(Arc<Inner>);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Progress {
    stage: &'static str,
    percent: f32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Analysis {
    file_name: String,
    duration_secs: f32,
    has_video: bool,
    waveform: Vec<f32>,
    words: Vec<Word>,
    cuts: Vec<Cut>,
}

/// Menandai pekerjaan berjalan, dan melepasnya juga saat gagal.
struct Busy(Arc<Inner>);

impl Busy {
    fn begin(inner: &Arc<Inner>) -> Result<Self, String> {
        if inner.busy.swap(true, Ordering::SeqCst) {
            return Err("Masih ada proses yang berjalan".to_string());
        }
        inner.cancel.store(false, Ordering::SeqCst);
        Ok(Self(Arc::clone(inner)))
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.busy.store(false, Ordering::SeqCst);
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| format!("Kesalahan proses: {e}"))?
        .map_err(|e| e.to_string())
}

fn to_mono16k(audio: &DecodedAudio) -> Vec<f32> {
    let n = audio.num_channels().max(1) as f32;
    let mixed: Vec<f32> = (0..audio.num_frames()).map(|f| audio.channels.iter().map(|c| c[f]).sum::<f32>() / n).collect();
    resample_channel(&mixed, audio.sample_rate, RATE as u32)
}

impl Inner {
    fn session(&self) -> Result<Arc<Session>> {
        self.session
            .lock()
            .map_err(|_| anyhow!("Memori hasil bermasalah"))?
            .clone()
            .ok_or_else(|| anyhow!("Pilih rekaman dulu"))
    }
}

#[tauri::command]
pub fn tidy_status() -> ModelStatus {
    transcribe::status()
}

#[tauri::command]
pub async fn tidy_install(app: AppHandle, state: State<'_, TidyState>) -> Result<ModelStatus, String> {
    let busy = Busy::begin(&state.0)?;
    blocking(move || {
        transcribe::install(&busy.0.cancel, |done| {
            let percent = done as f32 / transcribe::status().total_bytes as f32 * 100.0;
            let _ = app.emit("tidy-progress", Progress { stage: "Mengunduh mesin transkrip…", percent });
        })?;
        Ok(transcribe::status())
    })
    .await
}

#[tauri::command]
pub fn tidy_uninstall(state: State<'_, TidyState>) -> Result<ModelStatus, String> {
    let _busy = Busy::begin(&state.0)?;
    transcribe::uninstall().map_err(|e| e.to_string())?;
    Ok(transcribe::status())
}

#[tauri::command]
pub fn tidy_cancel(state: State<'_, TidyState>) {
    state.0.cancel.store(true, Ordering::SeqCst);
}

#[tauri::command]
pub async fn tidy_analyze(
    app: AppHandle,
    state: State<'_, TidyState>,
    path: String,
    lang: String,
    options: Options,
) -> Result<Analysis, String> {
    let busy = Busy::begin(&state.0)?;
    blocking(move || {
        let emit = |stage, percent| {
            let _ = app.emit("tidy-progress", Progress { stage, percent });
        };
        emit("Membaca rekaman…", 0.0);
        let path = PathBuf::from(path);
        let audio = decode_audio_file(&path)?;
        let mono = to_mono16k(&audio);
        let activity = Activity::new(&mono);
        let words = transcribe::transcribe(&mono, &activity, &lang, &busy.0.cancel, |done| {
            emit("Menulis transkrip…", 2.0 + done * 98.0)
        })?;
        if words.is_empty() {
            return Err(anyhow!("Tidak ada ucapan yang terdengar di rekaman ini"));
        }
        let analysis = Analysis {
            file_name: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            duration_secs: audio.duration_secs(),
            has_video: timeline::probe_video(&path).is_some(),
            waveform: compute_waveform_peaks(&audio.channels, WAVE_POINTS),
            cuts: detect(&activity, &words, &options),
            words: words.clone(),
        };
        *busy.0.session.lock().map_err(|_| anyhow!("Memori hasil bermasalah"))? =
            Some(Arc::new(Session { path, audio, activity, words }));
        Ok(analysis)
    })
    .await
}

/// Mencari ulang potongan dengan pengaturan lain, tanpa mengulang transkrip.
#[tauri::command]
pub fn tidy_detect(state: State<'_, TidyState>, options: Options) -> Result<Vec<Cut>, String> {
    let session = state.0.session().map_err(|e| e.to_string())?;
    Ok(detect(&session.activity, &session.words, &options))
}

/// Rekaman asli (mono, ringan) untuk diputar; potongannya dilompati oleh pemutar.
#[tauri::command]
pub async fn tidy_audio(state: State<'_, TidyState>) -> Result<Response, String> {
    let session = state.0.session().map_err(|e| e.to_string())?;
    blocking(move || {
        let n = session.audio.num_channels().max(1) as f32;
        let mono: Vec<f32> = (0..session.audio.num_frames())
            .map(|f| session.audio.channels.iter().map(|c| c[f]).sum::<f32>() / n)
            .collect();
        encode_wav_to_bytes(&[resample_channel(&mono, session.audio.sample_rate, PREVIEW_RATE)], PREVIEW_RATE, BitDepth::Int16)
    })
    .await
    .map(Response::new)
}

/// Menyimpan hasil. `format` "xml" menulis timeline untuk Premiere/DaVinci; selain itu berkas audio.
#[tauri::command]
pub async fn tidy_export(
    state: State<'_, TidyState>,
    path: String,
    format: String,
    cuts: Vec<(f32, f32)>,
) -> Result<(), String> {
    let session = state.0.session().map_err(|e| e.to_string())?;
    blocking(move || {
        let path = Path::new(&path);
        if path == session.path {
            return Err(anyhow!("Pilih nama lain, supaya rekaman asli tidak tertimpa"));
        }
        let total = session.audio.duration_secs();
        let keep = timeline::keep_ranges(&cuts, total);
        if keep.is_empty() {
            return Err(anyhow!("Semua bagian terpotong, tidak ada yang bisa disimpan"));
        }
        let format = match format.as_str() {
            "xml" => {
                let video = timeline::probe_video(&session.path);
                let xml = timeline::to_xml(
                    &session.path,
                    video,
                    session.audio.sample_rate,
                    session.audio.num_channels(),
                    total,
                    &keep,
                );
                return Ok(std::fs::write(path, xml)?);
            }
            "mp4" => OutputFormat::Mp4,
            "flac" => OutputFormat::Flac,
            _ => OutputFormat::Wav,
        };
        let rendered = timeline::render(&session.audio.channels, session.audio.sample_rate, &keep);
        write_audio_file(path, &rendered, session.audio.sample_rate, format, BitDepth::Int24)
    })
    .await
}

#[tauri::command]
pub fn tidy_close(state: State<'_, TidyState>) {
    if let Ok(mut session) = state.0.session.lock() {
        *session = None;
    }
}
