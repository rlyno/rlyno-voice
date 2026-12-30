//! Transkripsi lokal dengan Whisper large-v3-turbo (whisper.cpp), dengan waktu per kata.

use super::detect::{Activity, TimedWord, Word, RATE};
use crate::models::app_models_dir;
use crate::tts::install::{download_verified, CANCELLED};
use anyhow::{anyhow, Result};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use whisper_rs::{
    DtwMode, DtwModelPreset, DtwParameters, FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters,
};

const MODEL_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin";
const MODEL_SHA256: &str = "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2";
const MODEL_BYTES: u64 = 574_041_195;
const MAX_CHUNK_SECS: f32 = 28.0;

/// Whisper meniru gaya teks sebelumnya. Contoh yang penuh "eee" membuatnya lebih jarang merapikan ucapan.
const PROMPT_ID: &str = "Eee, jadi, emm, hari ini saya, saya mau, eee, cerita soal, anu, soal kopi. Emm, kopi itu, eh, kopi ini enak.";
const PROMPT_EN: &str = "Umm, so, uh, today I, I want to, umm, talk about, uh, about coffee. Umm, that coffee, uh, this coffee is good.";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelStatus {
    pub installed: bool,
    pub total_bytes: u64,
    pub downloaded_bytes: u64,
}

pub fn model_path() -> PathBuf {
    app_models_dir().join("ggml-large-v3-turbo-q5_0.bin")
}

pub fn status() -> ModelStatus {
    let len = |p: PathBuf| std::fs::metadata(p).map_or(0, |m| m.len());
    let installed = len(model_path()) == MODEL_BYTES;
    let part = len(app_models_dir().join("ggml-large-v3-turbo-q5_0.bin.part"));
    ModelStatus {
        installed,
        total_bytes: MODEL_BYTES,
        downloaded_bytes: if installed { MODEL_BYTES } else { part.min(MODEL_BYTES) },
    }
}

pub fn install(cancel: &AtomicBool, on_progress: impl FnMut(u64)) -> Result<()> {
    if status().installed {
        return Ok(());
    }
    std::fs::create_dir_all(app_models_dir())?;
    download_verified(MODEL_URL, MODEL_SHA256, MODEL_BYTES, &model_path(), cancel, on_progress)
}

pub fn uninstall() -> Result<()> {
    if model_path().exists() {
        std::fs::remove_file(model_path())?;
    }
    Ok(())
}

pub fn transcribe(
    mono16k: &[f32],
    activity: &Activity,
    lang: &str,
    cancel: &AtomicBool,
    on_progress: impl FnMut(f32),
) -> Result<Vec<Word>> {
    Ok(activity.place_words(&timed_words(mono16k, activity, lang, cancel, on_progress)?))
}

fn timed_words(
    mono16k: &[f32],
    activity: &Activity,
    lang: &str,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(f32),
) -> Result<Vec<TimedWord>> {
    whisper_rs::install_logging_hooks();
    let mut params = WhisperContextParameters::default();
    params.use_gpu(true).flash_attn(false).dtw_parameters(DtwParameters {
        mode: DtwMode::ModelPreset { model_preset: DtwModelPreset::LargeV3Turbo },
        ..Default::default()
    });
    let context = WhisperContext::new_with_params(model_path(), params)
        .map_err(|e| anyhow!("Mesin transkrip tidak bisa dibuka. Hapus lalu pasang lagi. ({e})"))?;
    let mut state = context.create_state().map_err(|e| anyhow!("Memori tidak cukup untuk transkrip. ({e})"))?;
    let eot = context.token_eot();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8) as i32;

    let chunks = activity.chunks(MAX_CHUNK_SECS);
    let mut words: Vec<TimedWord> = Vec::new();
    for (n, &(from, to)) in chunks.iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            return Err(anyhow!(CANCELLED));
        }
        on_progress(n as f32 / chunks.len() as f32);
        let range = |secs: f32| ((secs * RATE as f32) as usize).min(mono16k.len());
        let mut samples = mono16k[range(from)..range(to)].to_vec();
        // Whisper menolak potongan di bawah satu detik.
        samples.resize(samples.len().max(RATE + RATE / 10), 0.0);

        let mut run = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        run.set_language(Some(if lang == "en" { "en" } else { "id" }));
        run.set_initial_prompt(if lang == "en" { PROMPT_EN } else { PROMPT_ID });
        run.set_n_threads(threads);
        run.set_no_context(true);
        run.set_token_timestamps(true);
        run.set_print_special(false);
        run.set_print_progress(false);
        run.set_print_realtime(false);
        run.set_print_timestamps(false);
        state.full(run, &samples).map_err(|e| anyhow!("Transkrip gagal. Coba lagi. ({e})"))?;

        let mut tokens = Vec::new();
        for segment in state.as_iter() {
            for i in 0..segment.n_tokens() {
                let Some(token) = segment.get_token(i) else { continue };
                if token.token_id() >= eot {
                    continue;
                }
                let data = token.token_data();
                let at = if data.t_dtw >= 0 { data.t_dtw } else { data.t0 };
                tokens.push((token.to_bytes().map(<[u8]>::to_vec).unwrap_or_default(), from + at as f32 / 100.0));
            }
        }
        words.extend(join_tokens(&tokens, from, to));
    }
    on_progress(1.0);
    Ok(words)
}

/// Token Whisper adalah potongan kata; kata baru selalu diawali spasi. Satu huruf bisa terbagi ke dua
/// token, jadi byte digabung dulu sebelum dibaca sebagai teks.
fn join_tokens(tokens: &[(Vec<u8>, f32)], from: f32, to: f32) -> Vec<TimedWord> {
    let mut raw: Vec<(Vec<u8>, f32, f32)> = Vec::new();
    for (bytes, at) in tokens {
        // Tanda baca jatuh di jeda setelah kata, jadi waktunya tidak dipakai.
        let spoken = bytes.iter().any(|b| b.is_ascii_alphanumeric() || !b.is_ascii());
        match raw.last_mut() {
            Some((word, _, last)) if !bytes.starts_with(b" ") => {
                word.extend(bytes);
                if spoken {
                    *last = *at;
                }
            }
            _ => raw.push((bytes.clone(), *at, *at)),
        }
    }
    let mut previous = from;
    raw.into_iter()
        .filter_map(|(bytes, first, last)| {
            let text = String::from_utf8_lossy(&bytes).trim().to_string();
            // Tanda baca lepas dan catatan seperti "[Musik]" bukan ucapan.
            if !text.chars().any(char::is_alphanumeric) || text.starts_with(['[', '(']) {
                return None;
            }
            let first = first.clamp(previous, to.max(previous));
            previous = last.clamp(first, to.max(first));
            Some(TimedWord { text, first, last: previous })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_io::{write_audio_file, BitDepth, OutputFormat};
    use crate::tidy::timeline;

    #[test]
    fn tokens_become_words_in_time_order() {
        let t = |s: &str, at: f32| (s.as_bytes().to_vec(), at);
        let words = join_tokens(
            &[t(" Men", 1.0), t("yed", 1.2), t("uh", 1.3), t(" kopi", 1.8), t(".", 2.0), t(" [Musik]", 2.1), t(" enak", 1.5)],
            0.0,
            5.0,
        );
        let got: Vec<(&str, f32, f32)> = words.iter().map(|w| (w.text.as_str(), w.first, w.last)).collect();
        assert_eq!(got, [("Menyeduh", 1.0, 1.3), ("kopi.", 1.8, 1.8), ("enak", 1.8, 1.8)]);
    }

    /// Rekaman sungguhan: `RAPIKAN_WAV=/path/rekaman.m4a cargo test --release --lib real_recording -- --ignored --nocapture`
    /// `RAPIKAN_OUT=/path/hasil.wav` menyimpan suara setelah dipotong.
    #[test]
    #[ignore]
    fn real_recording() {
        let path = std::env::var("RAPIKAN_WAV").expect("isi RAPIKAN_WAV");
        install(&AtomicBool::new(false), |_| {}).unwrap();
        let decoded = crate::audio_io::decode_audio_file(path.as_ref()).unwrap();
        let mono = super::super::to_mono16k(&decoded);
        let activity = Activity::new(&mono);
        let began = std::time::Instant::now();
        let timed = timed_words(&mono, &activity, "id", &AtomicBool::new(false), |_| {}).unwrap();
        let words = activity.place_words(&timed);
        println!("durasi {:.1}s, transkrip {:.1}s", activity.duration(), began.elapsed().as_secs_f32());
        for (w, t) in words.iter().zip(&timed) {
            println!("{:7.2} {:7.2}  {}  (dtw {:.2} {:.2})", w.start, w.end, w.text, t.first, t.last);
        }
        let cuts = super::super::detect::detect(&activity, &words, &Default::default());
        for c in &cuts {
            println!("{c:?}");
        }
        if let Ok(out) = std::env::var("RAPIKAN_OUT") {
            let on: Vec<(f32, f32)> = cuts.iter().filter(|c| c.on).map(|c| (c.start, c.end)).collect();
            let keep = timeline::keep_ranges(&on, decoded.duration_secs());
            let rendered = timeline::render(&decoded.channels, decoded.sample_rate, &keep);
            write_audio_file(out.as_ref(), &rendered, decoded.sample_rate, OutputFormat::Wav, BitDepth::Int16).unwrap();
        }
        assert!(!words.is_empty());
    }
}
