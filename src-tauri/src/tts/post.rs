//! Perapian audio hasil sintesis (mono 48 kHz): pangkas hening, ratakan kenyaringan, ubah tempo.

use crate::dsp::{resample_channel, ENGINE_SAMPLE_RATE};
use anyhow::{anyhow, Context, Result};
use ebur128::{EbuR128, Mode};
use std::io::Cursor;

/// Target kenyaringan narasi, umum untuk video dan media sosial.
const TARGET_LUFS: f64 = -16.0;
/// Batas puncak setara -1,5 dBFS.
const PEAK_LIMIT: f32 = 0.841;
pub const MIN_TEMPO: f32 = 0.75;
pub const MAX_TEMPO: f32 = 1.4;

/// Membaca WAV dari memori menjadi mono 48 kHz.
pub fn decode_wav(bytes: &[u8]) -> Result<Vec<f32>> {
    let mut reader = hound::WavReader::new(Cursor::new(bytes)).context("Mesin suara mengirim audio yang tidak terbaca")?;
    let spec = reader.spec();
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32;
            reader.samples::<i32>().map(|s| s.map(|v| v as f32 * scale)).collect::<Result<_, _>>()?
        }
    };
    let channels = spec.channels.max(1) as usize;
    let mono: Vec<f32> = samples.chunks(channels).map(|f| f.iter().sum::<f32>() / channels as f32).collect();
    if mono.is_empty() {
        return Err(anyhow!("Mesin suara mengirim audio kosong"));
    }
    Ok(if spec.sample_rate == ENGINE_SAMPLE_RATE {
        mono
    } else {
        resample_channel(&mono, spec.sample_rate, ENGINE_SAMPLE_RATE)
    })
}

/// Buang hening di awal dan akhir, sisakan 80 ms supaya huruf pertama dan terakhir tidak terpotong.
pub fn trim_edges(audio: &[f32]) -> Vec<f32> {
    const THRESHOLD: f32 = 0.008;
    let pad = ENGINE_SAMPLE_RATE as usize * 80 / 1000;
    let Some(first) = audio.iter().position(|s| s.abs() > THRESHOLD) else {
        return audio.to_vec();
    };
    let last = audio.iter().rposition(|s| s.abs() > THRESHOLD).unwrap_or(first);
    audio[first.saturating_sub(pad)..(last + 1 + pad).min(audio.len())].to_vec()
}

/// Samakan kenyaringan semua bagian tanpa membuat puncaknya pecah.
pub fn normalize_loudness(audio: &mut [f32]) {
    let Ok(mut meter) = EbuR128::new(1, ENGINE_SAMPLE_RATE, Mode::I) else {
        return;
    };
    if meter.add_frames_f32(audio).is_err() {
        return;
    }
    let peak = audio.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    match meter.loudness_global() {
        Ok(lufs) if lufs.is_finite() && lufs > -65.0 && peak > 0.0 => {
            let gain = (10f64.powf((TARGET_LUFS - lufs) / 20.0) as f32).min(PEAK_LIMIT / peak);
            audio.iter_mut().for_each(|s| *s *= gain);
        }
        _ => {}
    }
}

/// Mengubah tempo tanpa mengubah nada (WSOLA: potongan 40 ms ditumpuk di titik yang paling cocok).
pub fn change_tempo(audio: &[f32], tempo: f32) -> Vec<f32> {
    const WIN: usize = 1920;
    const HOP: usize = WIN / 2;
    const SEARCH: usize = 480;
    let tempo = if tempo.is_finite() { tempo.clamp(MIN_TEMPO, MAX_TEMPO) } else { 1.0 };
    if (tempo - 1.0).abs() < 0.01 || audio.len() < WIN * 2 {
        return audio.to_vec();
    }
    let window: Vec<f32> = (0..WIN)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / WIN as f32).cos())
        .collect();
    let out_len = (audio.len() as f32 / tempo) as usize;
    let mut out = vec![0.0f32; out_len + WIN];
    // Setengah jendela pertama tidak punya pasangan tumpukan, jadi disalin apa adanya.
    out[..HOP].iter_mut().zip(audio).zip(&window).for_each(|((o, s), w)| *o += s * (1.0 - w));
    let last_start = audio.len() - WIN;
    let mut prev = 0usize;
    let mut k = 0usize;
    while k * HOP < out_len {
        let ideal = ((k * HOP) as f32 * tempo) as usize;
        let start = if k == 0 {
            0
        } else {
            let target = &audio[(prev + HOP).min(last_start)..][..HOP];
            let lo = ideal.saturating_sub(SEARCH).min(last_start);
            let hi = (ideal + SEARCH).min(last_start);
            let mut best = (f32::MIN, lo);
            let mut pos = lo;
            while pos <= hi {
                let (mut dot, mut energy) = (0.0f32, 1e-9f32);
                for i in (0..HOP).step_by(4) {
                    dot += target[i] * audio[pos + i];
                    energy += audio[pos + i] * audio[pos + i];
                }
                let score = dot / energy.sqrt();
                if score > best.0 {
                    best = (score, pos);
                }
                pos += 4;
            }
            best.1
        };
        for i in 0..WIN {
            out[k * HOP + i] += audio[start + i] * window[i];
        }
        prev = start;
        k += 1;
    }
    out.truncate(out_len);
    out
}

/// Menyambung semua bagian dengan jeda di antaranya.
pub fn join_with_gap(parts: &[Vec<f32>], gap_secs: f32) -> Vec<f32> {
    let gap = vec![0.0f32; (gap_secs * ENGINE_SAMPLE_RATE as f32) as usize];
    parts.join(&gap[..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_io::{encode_wav_to_bytes, BitDepth};

    fn tone(secs: f32, freq: f32, amp: f32) -> Vec<f32> {
        (0..(secs * 48_000.0) as usize)
            .map(|i| amp * (2.0 * std::f32::consts::PI * freq * i as f32 / 48_000.0).sin())
            .collect()
    }

    fn crossings(a: &[f32]) -> f32 {
        a.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f32 / (a.len() as f32 / 48_000.0)
    }

    #[test]
    fn wav_roundtrip_downmixes_and_resamples() {
        let ch = tone(0.5, 200.0, 0.5);
        let bytes = encode_wav_to_bytes(&[ch.clone(), ch], 24_000, BitDepth::Int16).unwrap();
        let mono = decode_wav(&bytes).unwrap();
        assert!((mono.len() as i64 - 48_000).abs() < 50);
        assert!(decode_wav(b"bukan wav").is_err());
    }

    #[test]
    fn trim_removes_silence_but_keeps_padding() {
        let mut a = vec![0.0; 48_000];
        a.extend(tone(0.5, 200.0, 0.5));
        a.extend(vec![0.0; 48_000]);
        let t = trim_edges(&a);
        assert!((t.len() as i64 - (24_000 + 2 * 3_840)).abs() < 20);
        assert_eq!(trim_edges(&[0.0; 10]).len(), 10);
    }

    #[test]
    fn loudness_is_evened_out_without_clipping() {
        let (mut quiet, mut loud) = (tone(2.0, 300.0, 0.02), tone(2.0, 300.0, 0.9));
        normalize_loudness(&mut quiet);
        normalize_loudness(&mut loud);
        let peak = |a: &[f32]| a.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        assert!((peak(&quiet) - peak(&loud)).abs() < 0.02);
        assert!(peak(&loud) <= PEAK_LIMIT + 1e-4);
        normalize_loudness(&mut []);
    }

    #[test]
    fn tempo_changes_length_not_pitch() {
        let a = tone(2.0, 220.0, 0.5);
        for tempo in [0.75f32, 1.2, 1.4] {
            let b = change_tempo(&a, tempo);
            assert!((b.len() as f32 * tempo / a.len() as f32 - 1.0).abs() < 0.01);
            assert!((crossings(&b) - 220.0).abs() < 5.0, "nada {} pada tempo {tempo}", crossings(&b));
            let mid = &b[9_600..b.len() - 9_600];
            let peak = mid.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            assert!((0.4..0.6).contains(&peak), "puncak {peak}");
        }
        assert_eq!(change_tempo(&a, 1.0), a);
        assert_eq!(change_tempo(&a, f32::NAN), a);
    }

    #[test]
    fn join_inserts_gap_only_between_parts() {
        let j = join_with_gap(&[vec![1.0; 10], vec![1.0; 10]], 0.5);
        assert_eq!(j.len(), 20 + 24_000);
        assert_eq!(join_with_gap(&[vec![1.0; 10]], 0.5).len(), 10);
    }
}
