use anyhow::{anyhow, Result};
use rlyno_voice_lib::{
    audio_io::{decode_audio_file, write_audio_file, BitDepth, OutputFormat},
    dsp::{mix_wet_dry, resample_channel, ENGINE_SAMPLE_RATE},
    engine::{EnhanceOptions, EngineManager},
    models::EngineMode,
};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

fn print_usage() {
    eprintln!(
        "RLYNO-Voice CLI — Cross-Platform Studio Voice Enhancer\n\n\
         Penggunaan:\n  \
         rlyno-voice-cli --input <berkas_masuk> --output <berkas_keluar> [--mode fast|studio] [--strength 0.0..1.0] [--format wav|flac|mp4] [--bits 16|24|32f] [--mono]\n"
    );
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        print_usage();
        return Ok(());
    }

    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut mode = EngineMode::Fast;
    let mut strength: f32 = 1.0;
    let mut format = OutputFormat::Wav;
    let mut bit_depth = BitDepth::Int24;
    let mut force_mono = false;
    let mut prefer_hw_accel = true;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-i" | "--input" => {
                i += 1;
                input = args.get(i).map(PathBuf::from);
            }
            "-o" | "--output" => {
                i += 1;
                output = args.get(i).map(PathBuf::from);
            }
            "-m" | "--mode" => {
                i += 1;
                mode = match args.get(i).map(|s| s.as_str()) {
                    Some("studio") => EngineMode::Studio,
                    Some("fast") => EngineMode::Fast,
                    other => return Err(anyhow!("Mode tidak dikenal: {other:?} (gunakan fast|studio)")),
                };
            }
            "-s" | "--strength" => {
                i += 1;
                strength = args
                    .get(i)
                    .ok_or_else(|| anyhow!("Nilai --strength diperlukan"))?
                    .parse::<f32>()?
                    .clamp(0.0, 1.0);
            }
            "-f" | "--format" => {
                i += 1;
                format = match args.get(i).map(|s| s.as_str()) {
                    Some("flac") => OutputFormat::Flac,
                    Some("wav") => OutputFormat::Wav,
                    Some("mp4") | Some("m4a") => OutputFormat::Mp4,
                    other => {
                        return Err(anyhow!(
                            "Format tidak dikenal: {other:?} (gunakan wav|flac|mp4)"
                        ))
                    }
                };
            }
            "-b" | "--bits" => {
                i += 1;
                bit_depth = match args.get(i).map(|s| s.as_str()) {
                    Some("16") => BitDepth::Int16,
                    Some("24") => BitDepth::Int24,
                    Some("32f") => BitDepth::Float32,
                    other => return Err(anyhow!("Bit depth tidak dikenal: {other:?} (16|24|32f)")),
                };
            }
            "--mono" => force_mono = true,
            "--cpu" => prefer_hw_accel = false,
            other => return Err(anyhow!("Argumen tidak dikenal: {other}")),
        }
        i += 1;
    }

    let in_path = input.ok_or_else(|| anyhow!("Argumen --input wajib diisi"))?;
    let out_path = output.ok_or_else(|| anyhow!("Argumen --output wajib diisi"))?;

    eprintln!("[RLYNO-Voice] Membaca {} ...", in_path.display());
    let decoded = decode_audio_file(&in_path)?;
    eprintln!(
        "[RLYNO-Voice] Durasi: {:.2}s | {} Hz | {} kanal | Mode: {}",
        decoded.duration_secs(),
        decoded.sample_rate,
        decoded.num_channels(),
        mode.display_name()
    );

    let mut manager = EngineManager::default();
    let cancel = AtomicBool::new(false);
    let opts = EnhanceOptions {
        mode,
        force_mono,
        prefer_hw_accel,
    };

    let mut last_pct = -10i32;
    let res = manager.enhance_decoded(&decoded, &opts, &cancel, |stage, frac| {
        let pct = (frac * 100.0).round() as i32;
        if pct - last_pct >= 20 || pct == 100 {
            eprintln!("  [{pct:>3}%] {stage}");
            last_pct = pct;
        }
    })?;

    let mixed: Vec<Vec<f32>> = res
        .dry_48k
        .iter()
        .zip(res.clean_48k.iter())
        .map(|(d, c)| {
            let w = mix_wet_dry(d, c, strength);
            resample_channel(&w, ENGINE_SAMPLE_RATE, res.orig_sample_rate)
        })
        .collect();

    write_audio_file(&out_path, &mixed, res.orig_sample_rate, format, bit_depth)?;

    println!(
        "OK | out={} | lufs={:.1} LUFS | nr_db={:.1} dB | time={} ms | rtf={:.3}x | ep={}",
        out_path.display(),
        res.input_lufs,
        res.noise_reduction_db,
        res.processing_ms,
        res.rtf,
        res.accelerator_used
    );
    Ok(())
}
