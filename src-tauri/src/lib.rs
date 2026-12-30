pub mod audio_io;
pub mod dsp;
pub mod engine;
pub mod models;
pub mod tidy;
pub mod tts;
#[cfg(target_os = "windows")]
pub mod win_aac;

use audio_io::{
    decode_audio_file, encode_wav_to_bytes, write_audio_file, BitDepth, OutputFormat,
};
use dsp::{mix_wet_dry, resample_channel, ENGINE_SAMPLE_RATE};
use engine::{EnhanceOptions, EnhancementResult, EngineManager, hardware_accelerator_label};
use models::{ensure_model_downloaded, list_models_status, EngineMode, ModelStatusInfo};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use tauri::{ipc::Response, AppHandle, Emitter, State};

pub struct CachedJob {
    pub source_path: PathBuf,
    pub result: EnhancementResult,
}

pub struct AppState {
    pub engine: Arc<Mutex<EngineManager>>,
    pub jobs: Arc<Mutex<HashMap<String, CachedJob>>>,
    pub cancel_flag: Arc<AtomicBool>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            engine: Arc::new(Mutex::new(EngineManager::default())),
            jobs: Arc::new(Mutex::new(HashMap::new())),
            cancel_flag: Arc::new(AtomicBool::new(false)),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemSummary {
    pub os: &'static str,
    pub arch: &'static str,
    pub hardware_label: &'static str,
    pub models: Vec<ModelStatusInfo>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgressPayload {
    pub mode: EngineMode,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub percent: f32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnhanceProgressPayload {
    pub job_id: String,
    pub stage: String,
    pub percent: f32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessFileRequest {
    pub job_id: String,
    pub file_path: String,
    pub mode: EngineMode,
    pub force_mono: bool,
    pub prefer_hw_accel: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessedJobSummary {
    pub job_id: String,
    pub mode_used: EngineMode,
    pub file_path: String,
    pub file_name: String,
    pub orig_sample_rate: u32,
    pub channels: usize,
    pub duration_secs: f32,
    pub dual_mono_optimized: bool,
    pub input_lufs: f64,
    pub noise_reduction_db: f32,
    pub processing_ms: u64,
    pub rtf: f32,
    pub accelerator_used: String,
    pub waveform_dry: Vec<f32>,
    pub waveform_clean: Vec<f32>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportJobRequest {
    pub job_id: String,
    pub output_path: Option<String>,
    pub file_prefix: String,
    pub file_suffix: String,
    pub strength: f32,
    pub format: OutputFormat,
    pub bit_depth: BitDepth,
    /// `0` preserves original file sample rate; otherwise resamples to `44100`, `48000`, or `96000`.
    pub sample_rate: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportJobResponse {
    pub output_path: String,
    pub sample_rate: u32,
}

#[tauri::command]
fn get_system_info() -> SystemSummary {
    SystemSummary {
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        hardware_label: hardware_accelerator_label(),
        models: list_models_status(),
    }
}

#[tauri::command]
fn list_models() -> Vec<ModelStatusInfo> {
    list_models_status()
}

#[tauri::command]
async fn download_model(app: AppHandle, mode: EngineMode) -> Result<ModelStatusInfo, String> {
    tauri::async_runtime::spawn_blocking(move || {
        ensure_model_downloaded(mode, |dl, total| {
            let percent = if total > 0 {
                (dl as f32 / total as f32) * 100.0
            } else {
                0.0
            };
            let _ = app.emit(
                "model-download-progress",
                DownloadProgressPayload {
                    mode,
                    downloaded_bytes: dl,
                    total_bytes: total,
                    percent,
                },
            );
        })
        .map_err(|e| e.to_string())?;

        list_models_status()
            .into_iter()
            .find(|m| m.mode == mode)
            .ok_or_else(|| "Model tidak ditemukan setelah diunduh".to_string())
    })
    .await
    .map_err(|e| format!("Background task error: {e}"))?
}

#[tauri::command]
async fn process_audio_file(
    app: AppHandle,
    state: State<'_, AppState>,
    request: ProcessFileRequest,
) -> Result<ProcessedJobSummary, String> {
    let engine_arc = Arc::clone(&state.engine);
    let jobs_arc = Arc::clone(&state.jobs);
    let cancel_arc = Arc::clone(&state.cancel_flag);
    cancel_arc.store(false, Ordering::SeqCst);

    tauri::async_runtime::spawn_blocking(move || {
        let path = PathBuf::from(&request.file_path);
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("audio.wav")
            .to_string();

        let _ = app.emit(
            "enhance-progress",
            EnhanceProgressPayload {
                job_id: request.job_id.clone(),
                stage: "Membaca berkas audio…".to_string(),
                percent: 1.0,
            },
        );

        let decoded = decode_audio_file(&path).map_err(|e| e.to_string())?;
        let opts = EnhanceOptions {
            mode: request.mode,
            force_mono: request.force_mono,
            prefer_hw_accel: request.prefer_hw_accel,
        };

        let job_id_for_cb = request.job_id.clone();
        let app_for_cb = app.clone();

        let result = {
            let mut guard = engine_arc
                .lock()
                .map_err(|_| "Gagal mengunci state mesin audio".to_string())?;
            guard
                .enhance_decoded(&decoded, &opts, &cancel_arc, |stage, frac| {
                    let _ = app_for_cb.emit(
                        "enhance-progress",
                        EnhanceProgressPayload {
                            job_id: job_id_for_cb.clone(),
                            stage: stage.to_string(),
                            percent: (frac * 100.0).clamp(0.0, 100.0),
                        },
                    );
                })
                .map_err(|e| e.to_string())?
        };

        let summary = ProcessedJobSummary {
            job_id: request.job_id.clone(),
            mode_used: request.mode,
            file_path: request.file_path.clone(),
            file_name,
            orig_sample_rate: result.orig_sample_rate,
            channels: result.clean_48k.len(),
            duration_secs: result.duration_secs,
            dual_mono_optimized: result.dual_mono_optimized,
            input_lufs: result.input_lufs,
            noise_reduction_db: result.noise_reduction_db,
            processing_ms: result.processing_ms,
            rtf: result.rtf,
            accelerator_used: result.accelerator_used.clone(),
            waveform_dry: result.waveform_dry.clone(),
            waveform_clean: result.waveform_clean.clone(),
        };

        if let Ok(mut jobs) = jobs_arc.lock() {
            jobs.insert(
                request.job_id,
                CachedJob {
                    source_path: path,
                    result,
                },
            );
        }

        Ok(summary)
    })
    .await
    .map_err(|e| format!("Kesalahan thread pemrosesan: {e}"))?
}

#[tauri::command]
fn get_preview_wav(
    state: State<'_, AppState>,
    job_id: String,
    variant: String,
) -> Result<Response, String> {
    let jobs = state
        .jobs
        .lock()
        .map_err(|_| "Gagal membaca sesi pratinjau".to_string())?;
    let cached = jobs
        .get(&job_id)
        .ok_or_else(|| "Sesi audio tidak ditemukan di memori".to_string())?;

    let channels = if variant == "dry" {
        &cached.result.dry_48k
    } else {
        &cached.result.clean_48k
    };

    let bytes = encode_wav_to_bytes(channels, ENGINE_SAMPLE_RATE, BitDepth::Int16)
        .map_err(|e| e.to_string())?;
    Ok(Response::new(bytes))
}

fn default_export_path(
    source: &Path,
    prefix: &str,
    suffix: &str,
    format: OutputFormat,
) -> PathBuf {
    let parent = source.parent().unwrap_or_else(|| Path::new("."));
    let stem = source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("enhanced");
    let ext = match format {
        OutputFormat::Wav => "wav",
        OutputFormat::Flac => "flac",
        OutputFormat::Mp4 => "mp4",
    };
    let candidate = parent.join(format!("{prefix}{stem}{suffix}.{ext}"));
    if candidate == source {
        parent.join(format!("{prefix}{stem}-rlyno.{ext}"))
    } else {
        candidate
    }
}

#[tauri::command]
async fn export_enhanced_file(
    state: State<'_, AppState>,
    request: ExportJobRequest,
) -> Result<ExportJobResponse, String> {
    let jobs_arc = Arc::clone(&state.jobs);

    tauri::async_runtime::spawn_blocking(move || {
        let (source_path, dry_48k, clean_48k, orig_sr) = {
            let jobs = jobs_arc
                .lock()
                .map_err(|_| "Gagal mengakses cache audio".to_string())?;
            let cached = jobs
                .get(&request.job_id)
                .ok_or_else(|| "Sesi audio tidak ditemukan".to_string())?;
            (
                cached.source_path.clone(),
                cached.result.dry_48k.clone(),
                cached.result.clean_48k.clone(),
                cached.result.orig_sample_rate,
            )
        };

        let target_sr = if request.sample_rate == 0 {
            orig_sr
        } else {
            request.sample_rate
        };

        let mixed_channels: Vec<Vec<f32>> = dry_48k
            .iter()
            .zip(clean_48k.iter())
            .map(|(d, c)| {
                let blended = mix_wet_dry(d, c, request.strength);
                resample_channel(&blended, ENGINE_SAMPLE_RATE, target_sr)
            })
            .collect();

        let out_path = match &request.output_path {
            Some(custom) if !custom.trim().is_empty() => PathBuf::from(custom),
            _ => default_export_path(
                &source_path,
                &request.file_prefix,
                &request.file_suffix,
                request.format,
            ),
        };

        write_audio_file(
            &out_path,
            &mixed_channels,
            target_sr,
            request.format,
            request.bit_depth,
        )
        .map_err(|e| e.to_string())?;

        Ok(ExportJobResponse {
            output_path: out_path.to_string_lossy().into_owned(),
            sample_rate: target_sr,
        })
    })
    .await
    .map_err(|e| format!("Kesalahan ekspor: {e}"))?
}

#[tauri::command]
fn cancel_processing(state: State<'_, AppState>) {
    state.cancel_flag.store(true, Ordering::SeqCst);
}

#[tauri::command]
fn remove_cached_job(state: State<'_, AppState>, job_id: String) {
    if let Ok(mut jobs) = state.jobs.lock() {
        let prefix = format!("{job_id}:");
        jobs.retain(|k, _| k != &job_id && !k.starts_with(&prefix));
    }
}

#[tauri::command]
fn get_sample_audio_path() -> Result<String, String> {
    let fname = "sampel_suara_bising_gema.wav";
    if let Ok(cwd) = std::env::current_dir() {
        for cand in [
            cwd.join("models").join(fname),
            cwd.parent()
                .map(|p| p.join("models").join(fname))
                .unwrap_or_default(),
        ] {
            if cand.is_file() {
                return Ok(cand.to_string_lossy().into_owned());
            }
        }
    }

    // Fallback: synthesize a real WAV file on disk so both Fast & Studio ONNX models process it
    let out = std::env::temp_dir().join(fname);
    if !out.is_file() {
        let sr = 48_000usize;
        let len = sr * 4;
        let mut clean = vec![0.0f32; len];
        for (i, sample) in clean.iter_mut().enumerate() {
            let t = i as f32 / sr as f32;
            let env = (-((t - 0.7) / 0.25).powi(2)).exp()
                + 0.9 * (-((t - 1.85) / 0.30).powi(2)).exp()
                + 0.95 * (-((t - 3.05) / 0.32).powi(2)).exp();
            let f0 = 138.0 + 16.0 * (2.0 * std::f32::consts::PI * 1.6 * t).sin();
            let mut v = 0.0f32;
            for k in 1..=7 {
                v += (0.36 / k as f32) * (2.0 * std::f32::consts::PI * f0 * k as f32 * t).sin();
            }
            *sample = env * v;
        }
        let mut lfsr = 0x1357_9BDFu32;
        let mut noisy = vec![0.0f32; len];
        for i in 0..len {
            lfsr = lfsr.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let white = (lfsr as f32 / u32::MAX as f32) * 2.0 - 1.0;
            let rev = (if i >= 1680 { clean[i - 1680] * 0.34 } else { 0.0 })
                + (if i >= 4320 { clean[i - 4320] * 0.22 } else { 0.0 })
                + (if i >= 8800 { clean[i - 8800] * 0.14 } else { 0.0 });
            noisy[i] = (clean[i] + rev + white * 0.05).clamp(-0.98, 0.98);
        }
        write_audio_file(&out, &[noisy], sr as u32, OutputFormat::Wav, BitDepth::Int16)
            .map_err(|e| e.to_string())?;
    }
    Ok(out.to_string_lossy().into_owned())
}

/// Whether the window got the OS glass material (macOS vibrancy / Windows 11 Mica).
static NATIVE_GLASS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[tauri::command]
fn native_glass_supported() -> bool {
    NATIVE_GLASS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Put the OS glass material behind the (transparent) window. When the OS can't do it — e.g.
/// Windows 10 has no Mica — the web UI keeps its own opaque background, so nothing looks broken.
fn apply_native_glass(app: &tauri::App) {
    use tauri::Manager;
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    #[cfg(target_os = "macos")]
    let ok = {
        use window_vibrancy::{apply_vibrancy, NSVisualEffectMaterial, NSVisualEffectState};
        apply_vibrancy(
            &window,
            NSVisualEffectMaterial::UnderWindowBackground,
            Some(NSVisualEffectState::FollowsWindowActiveState),
            None,
        )
        .is_ok()
    };
    #[cfg(target_os = "windows")]
    let ok = window_vibrancy::apply_mica(&window, None).is_ok();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let ok = {
        let _ = &window;
        false
    };
    NATIVE_GLASS.store(ok, std::sync::atomic::Ordering::Relaxed);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_process::init())
        .manage(AppState::default())
        .manage(tts::TtsState::default())
        .manage(tidy::TidyState::default())
        .setup(|app| {
            apply_native_glass(app);
            // Setelah "Mulai ulang" untuk pembaruan, proses baru dibuka dari latar belakang dan
            // macOS tidak otomatis membawanya ke depan; jendelanya bisa tertutup jendela lain dan
            // terlihat seperti aplikasi hilang. Tampilkan dan fokuskan jendela secara eksplisit.
            {
                use tauri::Manager;
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.unminimize();
                    let _ = window.set_focus();
                }
            }
            // Pembaruan dalam aplikasi: cek latest.json di rilis GitHub, unduh, pasang, buka ulang.
            #[cfg(desktop)]
            app.handle().plugin(tauri_plugin_updater::Builder::new().build())?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_system_info,
            list_models,
            download_model,
            process_audio_file,
            get_preview_wav,
            export_enhanced_file,
            cancel_processing,
            remove_cached_job,
            get_sample_audio_path,
            native_glass_supported,
            tts::tts_status,
            tts::tts_install,
            tts::tts_cancel_install,
            tts::tts_uninstall,
            tts::tts_voices,
            tts::tts_voice_audio,
            tts::tts_design,
            tts::tts_prepare_sample,
            tts::tts_try_voice,
            tts::tts_save_voice,
            tts::tts_delete_voice,
            tts::tts_split,
            tts::tts_generate,
            tts::tts_cancel,
            tts::tts_drop_parts,
            tts::tts_render,
            tts::tts_export,
            tidy::tidy_status,
            tidy::tidy_install,
            tidy::tidy_uninstall,
            tidy::tidy_cancel,
            tidy::tidy_analyze,
            tidy::tidy_detect,
            tidy::tidy_audio,
            tidy::tidy_export,
            tidy::tidy_close
        ])
        .build(tauri::generate_context!())
        .expect("Gagal menjalankan aplikasi desktop RLYNO-Voice")
        .run(|app, event| {
            // Proses mesin suara tidak ikut mati sendiri saat aplikasi ditutup.
            if let tauri::RunEvent::Exit = event {
                use tauri::Manager;
                app.state::<tts::TtsState>().0.server.cancel();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::dsp::*;

    #[test]
    fn raised_cosine_fade_is_partition_of_unity() {
        let win = make_raised_cosine_fade(ENGINE_CROSSFADE_LEN);
        assert_eq!(win.len(), ENGINE_CROSSFADE_LEN);
        assert!(win[0].abs() < 1e-6);
        assert!((win[ENGINE_CROSSFADE_LEN - 1] - 1.0).abs() < 1e-6);
        for i in 0..ENGINE_CROSSFADE_LEN {
            let complement = win[ENGINE_CROSSFADE_LEN - 1 - i];
            assert!((win[i] + complement - 1.0).abs() < 1e-5);
        }
    }

    #[test]
    fn stft_istft_roundtrip_vorbis_and_hamming() {
        let sr = 48_000usize;
        let signal: Vec<f32> = (0..sr)
            .map(|n| {
                let t = n as f32 / sr as f32;
                0.4 * (2.0 * std::f32::consts::PI * 220.0 * t).sin()
                    + 0.2 * (2.0 * std::f32::consts::PI * 1760.0 * t).cos()
            })
            .collect();

        // 1. DPDFNet Vorbis centered STFT/iSTFT
        let vorbis = StftEngine {
            n_fft: 960,
            hop_length: 480,
            window: make_vorbis_window(960),
            center: true,
            pad_reflect: true,
            normalized: false,
        };
        let spec_v = vorbis.forward(&signal);
        let rec_v = vorbis.inverse(&spec_v);
        assert_eq!(rec_v.len(), signal.len());
        let max_err_v = signal
            .iter()
            .zip(rec_v.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(max_err_v < 1e-4, "Vorbis roundtrip err: {max_err_v}");

        // 2. MossFormer2 symmetric Hamming uncentered STFT/iSTFT (1920 / 384)
        let ham_len = 1920 + 120 * 384;
        let sub = &signal[..ham_len];
        let hamming = StftEngine {
            n_fft: 1920,
            hop_length: 384,
            window: make_symmetric_hamming_window(1920),
            center: false,
            pad_reflect: false,
            normalized: false,
        };
        let spec_h = hamming.forward(sub);
        let rec_h = hamming.inverse(&spec_h);
        assert_eq!(rec_h.len(), sub.len());
        let max_err_h = sub
            .iter()
            .zip(rec_h.iter())
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(max_err_h < 1e-4, "Hamming roundtrip err: {max_err_h}");
    }
}
