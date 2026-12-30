//! Buat Suara: narasi dari naskah, dengan suara dari prompt atau dari sampel rekaman.

pub mod install;
pub mod post;
pub mod server;
pub mod store;
pub mod text;

use crate::audio_io::{decode_audio_file, encode_wav_to_bytes, write_audio_file, BitDepth, OutputFormat};
use crate::dsp::ENGINE_SAMPLE_RATE;
use crate::engine::{EngineManager, EnhanceOptions};
use crate::models::EngineMode;
use crate::AppState;
use install::InstallStatus;
use serde::Serialize;
use server::{Reference, VoiceServer};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use store::{Voice, VoiceKind, VoiceStore};
use tauri::{ipc::Response, AppHandle, Emitter, State};

/// Jeda antar bagian di hasil akhir.
const GAP_SECS: f32 = 0.35;
const MIN_SAMPLE_SECS: f32 = 3.0;
const MAX_SAMPLE_SECS: f32 = 30.0;

/// Kalimat contoh (sekitar 8 detik). Rekamannya menjadi acuan, jadi bahasanya menentukan logat suara.
const SAMPLE_ID: &str = "Halo semuanya! Hari ini kita bahas satu kabar terbaru soal teknologi, dan kenapa ini penting buat kerjaan kamu sehari-hari.";
const SAMPLE_EN: &str = "Hi everyone! Today we're looking at one of the latest updates in tech, and why it matters for the work you do every day.";

pub struct Inner {
    pub server: VoiceServer,
    store: VoiceStore,
    /// Hasil per bagian: mono 48 kHz sebelum tempo diubah, jadi tempo bisa diganti tanpa membuat ulang.
    parts: Mutex<HashMap<String, Arc<Vec<f32>>>>,
    installing: AtomicBool,
    cancel_install: AtomicBool,
}

pub struct TtsState(pub Arc<Inner>);

impl Default for TtsState {
    fn default() -> Self {
        let store = VoiceStore::new(VoiceStore::default_root());
        store.clear_drafts();
        // Aplikasi yang berhenti mendadak meninggalkan mesin yang memakai beberapa GB memori.
        server::kill_leftover();
        Self(Arc::new(Inner::new(store)))
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct InstallProgress {
    downloaded_bytes: u64,
    total_bytes: u64,
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| format!("Kesalahan proses: {e}"))?
        .map_err(|e| e.to_string())
}

fn finish_audio(wav: &[u8]) -> anyhow::Result<Vec<f32>> {
    let mut audio = post::trim_edges(&post::decode_wav(wav)?);
    post::normalize_loudness(&mut audio);
    Ok(audio)
}

fn to_wav(audio: Vec<f32>) -> anyhow::Result<Vec<u8>> {
    encode_wav_to_bytes(&[audio], ENGINE_SAMPLE_RATE, BitDepth::Int16)
}

/// Seed tetap per suara dan pengambilan: teks yang sama memberi hasil yang sama, "Ulangi" memberi yang baru.
fn seed_for(id: &str, take: u32) -> u32 {
    let base = id.bytes().fold(2_166_136_261u32, |h, b| (h ^ b as u32).wrapping_mul(16_777_619));
    (base % 1_000_000_000).wrapping_add(take.wrapping_mul(7_919)) % 2_000_000_000
}

#[tauri::command]
pub fn tts_status() -> InstallStatus {
    install::status()
}

#[tauri::command]
pub async fn tts_install(app: AppHandle, state: State<'_, TtsState>) -> Result<InstallStatus, String> {
    let inner = Arc::clone(&state.0);
    if inner.installing.swap(true, Ordering::SeqCst) {
        return Err("Unduhan masih berjalan".to_string());
    }
    inner.cancel_install.store(false, Ordering::SeqCst);
    let job = Arc::clone(&inner);
    let result = blocking(move || {
        install::install(&job.cancel_install, |downloaded_bytes, total_bytes| {
            let _ = app.emit("tts-install-progress", InstallProgress { downloaded_bytes, total_bytes });
        })
    })
    .await;
    inner.installing.store(false, Ordering::SeqCst);
    result.map(|()| install::status())
}

#[tauri::command]
pub fn tts_cancel_install(state: State<'_, TtsState>) {
    state.0.cancel_install.store(true, Ordering::SeqCst);
}

#[tauri::command]
pub async fn tts_uninstall(state: State<'_, TtsState>) -> Result<InstallStatus, String> {
    let inner = Arc::clone(&state.0);
    if inner.installing.load(Ordering::SeqCst) {
        return Err("Batalkan unduhan dulu".to_string());
    }
    blocking(move || {
        inner.server.cancel();
        install::uninstall()?;
        Ok(install::status())
    })
    .await
}

#[tauri::command]
pub fn tts_voices(state: State<'_, TtsState>) -> Vec<Voice> {
    state.0.store.list()
}

/// Rekaman acuan suara tersimpan atau contoh yang belum disimpan.
#[tauri::command]
pub fn tts_voice_audio(state: State<'_, TtsState>, id: String) -> Result<Response, String> {
    state.0.store.audio(&id).map(Response::new).map_err(|e| e.to_string())
}

/// Membuat contoh suara dari deskripsi. Naskah tidak pernah dibuat langsung dari deskripsi: tanpa
/// acuan, orangnya berganti di setiap bagian.
#[tauri::command]
pub async fn tts_design(
    state: State<'_, TtsState>,
    description: String,
    lang: String,
    take: u32,
) -> Result<Voice, String> {
    let inner = Arc::clone(&state.0);
    blocking(move || {
        let description = text::sanitize_description(&description);
        if description.is_empty() {
            anyhow::bail!("Tulis dulu seperti apa suaranya");
        }
        let sentence = if lang == "en" { SAMPLE_EN } else { SAMPLE_ID };
        let seed = seed_for(&description, take);
        let wav = inner.server.synthesize(&format!("({description}){sentence}"), None, seed)?;
        inner.store.add_draft(VoiceKind::Prompt, &description, sentence, &finish_audio(&wav)?)
    })
    .await
}

/// Menyiapkan rekaman pengguna sebagai acuan: mono, dijernihkan (opsional), maksimal 30 detik.
#[tauri::command]
pub async fn tts_prepare_sample(
    app_state: State<'_, AppState>,
    state: State<'_, TtsState>,
    path: String,
    clean: bool,
) -> Result<Voice, String> {
    let inner = Arc::clone(&state.0);
    let engine = Arc::clone(&app_state.engine);
    blocking(move || {
        inner.prepare_sample(&engine, Path::new(&path), clean)
    })
    .await
}

#[tauri::command]
pub async fn tts_try_voice(
    state: State<'_, TtsState>,
    id: String,
    text: String,
    transcript: Option<String>,
    consent: bool,
    take: u32,
) -> Result<Response, String> {
    let inner = Arc::clone(&state.0);
    blocking(move || to_wav(inner.try_draft(&id, &text, transcript.as_deref(), consent, take)?)).await.map(Response::new)
}

#[tauri::command]
pub fn tts_save_voice(
    state: State<'_, TtsState>,
    id: String,
    name: String,
    transcript: Option<String>,
    consent: bool,
) -> Result<Voice, String> {
    state.0.store.save_draft(&id, &name, transcript.as_deref(), consent).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn tts_delete_voice(state: State<'_, TtsState>, id: String) -> Result<(), String> {
    state.0.store.delete(&id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn tts_split(text: String) -> Vec<String> {
    text::split_script(&text)
}

/// Membuat satu bagian naskah. Mengembalikan durasi dalam detik pada tempo 1×.
#[tauri::command]
pub async fn tts_generate(
    state: State<'_, TtsState>,
    part_id: String,
    voice_id: String,
    text: String,
    take: u32,
) -> Result<f32, String> {
    let inner = Arc::clone(&state.0);
    blocking(move || inner.generate(part_id, &voice_id, &text, take)).await
}

#[tauri::command]
pub async fn tts_cancel(state: State<'_, TtsState>) -> Result<(), String> {
    let inner = Arc::clone(&state.0);
    blocking(move || {
        inner.server.cancel();
        Ok(())
    })
    .await
}

#[tauri::command]
pub fn tts_drop_parts(state: State<'_, TtsState>, part_ids: Vec<String>) {
    if let Ok(mut parts) = state.0.parts.lock() {
        part_ids.iter().for_each(|id| {
            parts.remove(id);
        });
    }
}

impl Inner {
    fn new(store: VoiceStore) -> Self {
        Self {
            server: VoiceServer::default(),
            store,
            parts: Mutex::new(HashMap::new()),
            installing: AtomicBool::new(false),
            cancel_install: AtomicBool::new(false),
        }
    }

    fn generate(&self, part_id: String, voice_id: &str, text: &str, take: u32) -> anyhow::Result<f32> {
        let input = text::sanitize_input(text);
        if input.is_empty() {
            anyhow::bail!("Bagian ini tidak berisi teks");
        }
        let (voice, wav) = self.store.get(voice_id)?;
        let audio = self.speak(&input, &wav, &voice.transcript, seed_for(&voice.id, take))?;
        let duration = audio.len() as f32 / ENGINE_SAMPLE_RATE as f32;
        self.parts.lock().map_err(|_| anyhow::anyhow!("Memori hasil bermasalah"))?.insert(part_id, Arc::new(audio));
        Ok(duration)
    }

    fn speak(&self, input: &str, wav: &Path, transcript: &str, seed: u32) -> anyhow::Result<Vec<f32>> {
        finish_audio(&self.server.synthesize(input, Some(Reference { wav, transcript }), seed)?)
    }

    /// Membacakan teks bebas dengan contoh yang belum disimpan.
    fn try_draft(&self, id: &str, text: &str, transcript: Option<&str>, consent: bool, take: u32) -> anyhow::Result<Vec<f32>> {
        let (voice, wav) = self.store.get_draft(id)?;
        if voice.kind == VoiceKind::Sample {
            store::check_consent(consent)?;
        }
        let input: String = text::sanitize_input(text).chars().take(text::MAX_PART_CHARS).collect();
        if input.is_empty() {
            anyhow::bail!("Tulis dulu teks yang ingin dicoba");
        }
        let transcript = transcript.map(text::sanitize_input).unwrap_or(voice.transcript);
        self.speak(&input, &wav, &transcript, seed_for(&voice.id, take))
    }

    fn prepare_sample(&self, engine: &Mutex<EngineManager>, path: &Path, clean: bool) -> anyhow::Result<Voice> {
        let mut decoded = decode_audio_file(path)?;
        let limit = (MAX_SAMPLE_SECS * decoded.sample_rate as f32) as usize;
        decoded.channels.iter_mut().for_each(|c| c.truncate(limit));
        let mono = if clean {
            let options = EnhanceOptions { mode: EngineMode::Fast, force_mono: true, prefer_hw_accel: true };
            let result = engine
                .lock()
                .map_err(|_| anyhow::anyhow!("Mesin penjernih bermasalah"))?
                .enhance_decoded(&decoded, &options, &AtomicBool::new(false), |_, _| {})?;
            result.clean_48k.into_iter().next().unwrap_or_default()
        } else {
            let n = decoded.num_channels().max(1) as f32;
            let mixed: Vec<f32> =
                (0..decoded.num_frames()).map(|f| decoded.channels.iter().map(|c| c[f]).sum::<f32>() / n).collect();
            crate::dsp::resample_channel(&mixed, decoded.sample_rate, ENGINE_SAMPLE_RATE)
        };
        let mut audio = post::trim_edges(&mono);
        if (audio.len() as f32) < MIN_SAMPLE_SECS * ENGINE_SAMPLE_RATE as f32 {
            anyhow::bail!("Rekaman terlalu pendek. Pakai minimal 3 detik suara, idealnya 10–20 detik.");
        }
        post::normalize_loudness(&mut audio);
        self.store.add_draft(VoiceKind::Sample, "", "", &audio)
    }

    fn export(&self, part_ids: &[String], tempo: f32, path: &Path, format: OutputFormat) -> anyhow::Result<()> {
        write_audio_file(path, &[self.render(part_ids, tempo)?], ENGINE_SAMPLE_RATE, format, BitDepth::Int24)
    }

    fn render(&self, part_ids: &[String], tempo: f32) -> anyhow::Result<Vec<f32>> {
        let picked: Vec<Arc<Vec<f32>>> = {
            let parts = self.parts.lock().map_err(|_| anyhow::anyhow!("Memori hasil bermasalah"))?;
            part_ids
                .iter()
                .map(|id| parts.get(id).cloned().ok_or_else(|| anyhow::anyhow!("Ada bagian yang belum dibuat")))
                .collect::<anyhow::Result<_>>()?
        };
        if picked.is_empty() {
            anyhow::bail!("Belum ada suara untuk diputar atau disimpan");
        }
        let stretched: Vec<Vec<f32>> = picked.iter().map(|p| post::change_tempo(p, tempo)).collect();
        Ok(post::join_with_gap(&stretched, GAP_SECS))
    }
}

/// WAV gabungan dari satu atau beberapa bagian, untuk diputar.
#[tauri::command]
pub async fn tts_render(state: State<'_, TtsState>, part_ids: Vec<String>, tempo: f32) -> Result<Response, String> {
    let inner = Arc::clone(&state.0);
    blocking(move || to_wav(inner.render(&part_ids, tempo)?)).await.map(Response::new)
}

#[tauri::command]
pub async fn tts_export(
    state: State<'_, TtsState>,
    part_ids: Vec<String>,
    tempo: f32,
    path: String,
    format: OutputFormat,
) -> Result<(), String> {
    let inner = Arc::clone(&state.0);
    blocking(move || inner.export(&part_ids, tempo, Path::new(&path), format)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_is_stable_and_changes_per_take() {
        assert_eq!(seed_for("v1", 0), seed_for("v1", 0));
        assert_ne!(seed_for("v1", 0), seed_for("v1", 1));
        assert_ne!(seed_for("v1", 0), seed_for("v2", 0));
    }

    /// Uji dengan mesin dan model sungguhan (harus sudah terpasang):
    /// `cargo test --release --lib real_engine -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_engine_designs_clones_cancels_and_stops() {
        assert!(install::status().installed, "pasang mesin suara dulu");
        let root = std::env::temp_dir().join(format!("rlyno-real-{}", std::process::id()));
        let store = VoiceStore::new(root.clone());
        let server = Arc::new(VoiceServer::default());
        let wav = server.synthesize(&format!("(pria muda, hangat){SAMPLE_ID}"), None, 7).unwrap();
        let audio = finish_audio(&wav).unwrap();
        assert!(audio.len() > 4 * 48_000);
        let draft = store.add_draft(VoiceKind::Prompt, "pria muda", SAMPLE_ID, &audio).unwrap();
        let voice = store.save_draft(&draft.id, "Uji", None, false).unwrap();
        let (_, path) = store.get(&voice.id).unwrap();
        let speak = |s: &VoiceServer, t: &str| {
            s.synthesize(t, Some(Reference { wav: &path, transcript: &voice.transcript }), 7)
        };
        let first = speak(&server, "Halo, ini uji singkat.").unwrap();
        assert_eq!(first, speak(&server, "Halo, ini uji singkat.").unwrap(), "seed sama harus sama");

        let canceller = Arc::clone(&server);
        let handle = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(1500));
            canceller.cancel();
        });
        let long = "Kalimat ini sengaja dibuat panjang supaya sempat dibatalkan. ".repeat(6);
        assert_eq!(speak(&server, &long).unwrap_err().to_string(), install::CANCELLED);
        handle.join().unwrap();
        assert!(speak(&server, "Sudah bisa dipakai lagi.").is_ok(), "mesin harus pulih setelah dibatalkan");
        server.stop();
        let _ = std::fs::remove_dir_all(root);
    }

    fn tone_inner(name: &str) -> (Inner, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("rlyno-inner-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        (Inner::new(VoiceStore::new(root.join("voices"))), root)
    }

    #[test]
    fn export_joins_parts_and_rejects_missing_ones() {
        let (inner, root) = tone_inner("ekspor");
        let tone: Vec<f32> = (0..96_000).map(|i| 0.4 * (i as f32 * 0.03).sin()).collect();
        for id in ["a", "b"] {
            inner.parts.lock().unwrap().insert(id.into(), Arc::new(tone.clone()));
        }
        let ids = ["a".to_string(), "b".to_string()];
        let wav = root.join("hasil.wav");
        inner.export(&ids, 1.25, &wav, OutputFormat::Wav).unwrap();
        let secs = decode_audio_file(&wav).unwrap().num_frames() as f32 / 48_000.0;
        assert!((secs - (4.0 / 1.25 + GAP_SECS)).abs() < 0.05, "{secs}");
        #[cfg(target_os = "macos")]
        {
            let m4a = root.join("hasil.m4a");
            inner.export(&ids, 1.0, &m4a, OutputFormat::Mp4).unwrap();
            let decoded = decode_audio_file(&m4a).unwrap();
            assert!((decoded.num_frames() as f32 / decoded.sample_rate as f32 - 4.35).abs() < 0.2);
        }
        assert!(inner.export(&["c".to_string()], 1.0, &wav, OutputFormat::Wav).is_err());
        assert!(inner.export(&[], 1.0, &wav, OutputFormat::Wav).is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    /// Naskah panjang dengan mesin sungguhan; hasilnya ditulis ke $RLYNO_TEST_OUT untuk diperiksa.
    #[test]
    #[ignore]
    fn real_script_is_written_for_listening() {
        let out = std::path::PathBuf::from(std::env::var("RLYNO_TEST_OUT").expect("isi RLYNO_TEST_OUT"));
        let script = std::fs::read_to_string(out.join("naskah.txt")).unwrap();
        let (inner, root) = tone_inner("naskah");
        let wav = inner.server.synthesize(&format!("(wanita muda, ceria, jelas){SAMPLE_ID}"), None, 11).unwrap();
        let draft = inner.store.add_draft(VoiceKind::Prompt, "uji", SAMPLE_ID, &finish_audio(&wav).unwrap()).unwrap();
        let voice = inner.store.save_draft(&draft.id, "Uji", None, false).unwrap();
        let mut ids = Vec::new();
        for (i, part) in text::split_script(&script).iter().enumerate() {
            let id = format!("{i:02}");
            inner.generate(id.clone(), &voice.id, part, 0).unwrap();
            inner.export(std::slice::from_ref(&id), 1.0, &out.join(format!("bagian-{id}.wav")), OutputFormat::Wav).unwrap();
            ids.push(id);
        }
        inner.export(&ids, 1.0, &out.join("narasi.wav"), OutputFormat::Wav).unwrap();
        inner.export(&ids, 1.2, &out.join("narasi-tempo-1,2.m4a"), OutputFormat::Mp4).unwrap();
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn sample_is_trimmed_to_limit_and_short_ones_are_rejected() {
        let (inner, root) = tone_inner("sampel");
        let engine = Mutex::new(EngineManager::default());
        let write = |name: &str, secs: usize| {
            let tone: Vec<f32> = (0..secs * 44_100).map(|i| 0.3 * (i as f32 * 0.03).sin()).collect();
            let path = root.join(name);
            write_audio_file(&path, &[tone.clone(), tone], 44_100, OutputFormat::Wav, BitDepth::Int16).unwrap();
            path
        };
        let long = inner.prepare_sample(&engine, &write("panjang.wav", 40), false).unwrap();
        assert!((long.duration_secs - MAX_SAMPLE_SECS).abs() < 0.2, "{}", long.duration_secs);
        let refused = inner.try_draft(&long.id, "halo", None, false, 0).unwrap_err();
        assert!(refused.to_string().contains("berhak"), "mencoba sampel pun butuh izin");
        assert!(inner.try_draft(&long.id, " ", None, true, 0).is_err());
        assert!(inner.prepare_sample(&engine, &write("pendek.wav", 1), false).is_err());
        assert!(inner.prepare_sample(&engine, &root.join("tidak-ada.wav"), false).is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    /// Rekaman $RLYNO_TEST_OUT/sampel.wav dijernihkan, disimpan, lalu dipakai membaca satu kalimat.
    #[test]
    #[ignore]
    fn real_sample_becomes_a_voice() {
        let out = std::path::PathBuf::from(std::env::var("RLYNO_TEST_OUT").expect("isi RLYNO_TEST_OUT"));
        let (inner, root) = tone_inner("klon");
        let engine = Mutex::new(EngineManager::default());
        let draft = inner.prepare_sample(&engine, &out.join("sampel.wav"), true).unwrap();
        let tried = inner.try_draft(&draft.id, "Ini teks uji sebelum disimpan.", Some(""), true, 0).unwrap();
        assert!(tried.len() > 48_000);
        let voice = inner.store.save_draft(&draft.id, "Uji", None, true).unwrap();
        std::fs::copy(inner.store.get(&voice.id).unwrap().1, out.join("sampel-siap.wav")).unwrap();
        inner.generate("k".into(), &voice.id, "Halo, ini suara dari sampel rekaman, tanpa transkrip.", 0).unwrap();
        inner.export(&["k".to_string()], 1.0, &out.join("klon.wav"), OutputFormat::Wav).unwrap();
        let _ = std::fs::remove_dir_all(root);
    }
}
