use anyhow::{anyhow, Context, Result};
use flacenc::component::BitRepr;
use flacenc::error::Verify;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::Cursor;
use std::path::Path;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

#[derive(Debug, Clone)]
pub struct DecodedAudio {
    pub channels: Vec<Vec<f32>>,
    pub sample_rate: u32,
}

impl DecodedAudio {
    pub fn num_channels(&self) -> usize {
        self.channels.len()
    }

    pub fn num_frames(&self) -> usize {
        self.channels.first().map(|c| c.len()).unwrap_or(0)
    }

    pub fn duration_secs(&self) -> f32 {
        if self.sample_rate == 0 {
            0.0
        } else {
            self.num_frames() as f32 / self.sample_rate as f32
        }
    }

    /// Checks whether multi-channel audio
    /// contains identical dual-mono samples so inference only runs once.
    pub fn is_dual_mono(&self) -> bool {
        if self.channels.len() < 2 {
            return false;
        }
        let first = &self.channels[0];
        self.channels[1..].iter().all(|ch| {
            ch.len() == first.len()
                && ch
                    .iter()
                    .zip(first.iter())
                    .all(|(a, b)| (a - b).abs() <= 1e-5)
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormat {
    Wav,
    Flac,
    Mp4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BitDepth {
    #[serde(rename = "16")]
    Int16,
    #[serde(rename = "24")]
    Int24,
    #[serde(rename = "32f")]
    Float32,
}

pub fn decode_audio_file(path: &Path) -> Result<DecodedAudio> {
    match decode_via_symphonia(path) {
        Ok(audio) => Ok(audio),
        Err(sym_err) => decode_via_os_media_tool(path).with_context(|| {
            format!(
                "Gagal mendekode audio/video {} (Symphonia: {sym_err})",
                path.display()
            )
        }),
    }
}

fn decode_via_symphonia(path: &Path) -> Result<DecodedAudio> {
    let file = File::open(path)
        .with_context(|| format!("Gagal membuka berkas audio: {}", path.display()))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .with_context(|| format!("Format kontainer tidak dikenali: {}", path.display()))?;

    let mut format = probed.format;
    let codecs = symphonia::default::get_codecs();

    // Select the first decodable audio track so MP4/MOV/MKV files with video tracks work seamlessly
    let mut selected = None;
    for t in format.tracks() {
        if t.codec_params.codec == CODEC_TYPE_NULL {
            continue;
        }
        if let Ok(dec) = codecs.make(&t.codec_params, &DecoderOptions::default()) {
            let sr = t.codec_params.sample_rate.unwrap_or(48_000);
            let ch = t.codec_params.channels.map(|c| c.count()).unwrap_or(0);
            selected = Some((t.id, sr, ch, dec));
            break;
        }
    }

    let (track_id, mut sample_rate, mut num_channels, mut decoder) = selected
        .ok_or_else(|| anyhow!("Tidak ditemukan track audio yang didukung di berkas ini"))?;

    let mut planar: Vec<Vec<f32>> = Vec::new();
    let mut sample_buf: Option<SampleBuffer<f32>> = None;

    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(err) => return Err(anyhow!("Kesalahan membaca paket audio: {err}")),
        };

        if packet.track_id() != track_id {
            continue;
        }

        match decoder.decode(&packet) {
            Ok(decoded) => {
                let spec = *decoded.spec();
                sample_rate = spec.rate;
                let ch_count = spec.channels.count().max(1);
                if planar.is_empty() {
                    num_channels = ch_count;
                    planar = vec![Vec::new(); num_channels];
                }

                let capacity = decoded.capacity() as u64;
                if sample_buf
                    .as_ref()
                    .map(|b| b.capacity() < decoded.frames() * ch_count)
                    .unwrap_or(true)
                {
                    sample_buf = Some(SampleBuffer::<f32>::new(capacity, spec));
                }

                let buf = sample_buf.as_mut().unwrap();
                buf.copy_interleaved_ref(decoded);
                let samples = buf.samples();
                let frames = samples.len() / ch_count;
                for f in 0..frames {
                    for c in 0..num_channels.min(ch_count) {
                        let s = samples[f * ch_count + c];
                        planar[c].push(if s.is_finite() { s } else { 0.0 });
                    }
                }
            }
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(err) => return Err(anyhow!("Kesalahan dekode audio: {err}")),
        }
    }

    if planar.is_empty() || planar[0].is_empty() {
        return Err(anyhow!("Berkas audio kosong atau tidak memiliki sampel valid"));
    }

    Ok(DecodedAudio {
        channels: planar,
        sample_rate,
    })
}

pub fn encode_wav_to_bytes(
    channels: &[Vec<f32>],
    sample_rate: u32,
    bit_depth: BitDepth,
) -> Result<Vec<u8>> {
    if channels.is_empty() {
        return Err(anyhow!("Tidak ada kanal audio untuk diekspor"));
    }
    let ch_count = channels.len() as u16;
    let frames = channels[0].len();

    let spec = match bit_depth {
        BitDepth::Int16 => hound::WavSpec {
            channels: ch_count,
            sample_rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
        BitDepth::Int24 => hound::WavSpec {
            channels: ch_count,
            sample_rate,
            bits_per_sample: 24,
            sample_format: hound::SampleFormat::Int,
        },
        BitDepth::Float32 => hound::WavSpec {
            channels: ch_count,
            sample_rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        },
    };

    let mut cursor = Cursor::new(Vec::with_capacity(frames * ch_count as usize * 2 + 64));
    {
        let mut writer = hound::WavWriter::new(&mut cursor, spec)?;
        match bit_depth {
            BitDepth::Int16 => {
                for f in 0..frames {
                    for ch in channels {
                        let s = ch[f].clamp(-1.0, 1.0);
                        let q = (s * 32767.0).round() as i16;
                        writer.write_sample(q)?;
                    }
                }
            }
            BitDepth::Int24 => {
                for f in 0..frames {
                    for ch in channels {
                        let s = ch[f].clamp(-1.0, 1.0);
                        let q = (s * 8_388_607.0).round() as i32;
                        writer.write_sample(q)?;
                    }
                }
            }
            BitDepth::Float32 => {
                for f in 0..frames {
                    for ch in channels {
                        writer.write_sample(ch[f].clamp(-1.0, 1.0))?;
                    }
                }
            }
        }
        writer.finalize()?;
    }
    Ok(cursor.into_inner())
}

pub fn write_audio_file(
    path: &Path,
    channels: &[Vec<f32>],
    sample_rate: u32,
    format: OutputFormat,
    bit_depth: BitDepth,
) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    match format {
        OutputFormat::Wav => {
            let bytes = encode_wav_to_bytes(channels, sample_rate, bit_depth)?;
            std::fs::write(path, bytes)?;
        }
        OutputFormat::Flac => {
            let ch_count = channels.len();
            let frames = channels[0].len();
            let (bits, scale) = match bit_depth {
                BitDepth::Int16 => (16usize, 32_767.0f32),
                // FLAC standard integer PCM supports up to 24-bit natively in flacenc
                BitDepth::Int24 | BitDepth::Float32 => (24usize, 8_388_607.0f32),
            };

            let mut interleaved = Vec::with_capacity(frames * ch_count);
            for f in 0..frames {
                for ch in channels {
                    let s = ch[f].clamp(-1.0, 1.0);
                    interleaved.push((s * scale).round() as i32);
                }
            }

            let config = flacenc::config::Encoder::default()
                .into_verified()
                .map_err(|(_, e)| anyhow!("Konfigurasi FLAC tidak valid: {e:?}"))?;
            let source = flacenc::source::MemSource::from_samples(
                &interleaved,
                ch_count,
                bits,
                sample_rate as usize,
            );
            let stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size)
                .map_err(|e| anyhow!("Gagal mengenkode berkas FLAC: {e:?}"))?;

            let mut sink = flacenc::bitsink::ByteSink::new();
            stream
                .write(&mut sink)
                .map_err(|e| anyhow!("Gagal menulis bitstream FLAC: {e:?}"))?;
            let mut flac_bytes = sink.as_slice().to_vec();
            // RFC 9639 §8.2: fixed-blocksize streams (`0xfff8` ByFrame headers) require
            // STREAMINFO `min_block_size` (bytes 8..10) == `max_block_size` (bytes 10..12),
            // excluding the shorter final block.
            if flac_bytes.len() >= 14 && &flac_bytes[0..4] == b"fLaC" && (flac_bytes[4] & 0x7f) == 0
            {
                flac_bytes[8] = flac_bytes[10];
                flac_bytes[9] = flac_bytes[11];
            }
            std::fs::write(path, &flac_bytes)?;
        }
        OutputFormat::Mp4 => {
            encode_mp4_aac_file(path, channels, sample_rate)?;
        }
    }

    Ok(())
}

/// Fallback extractor for phone `.mp4` / `.mov` / `.3gp` recordings using HE-AACv2, xHE-AAC,
/// AMR, or video-container atoms not yet handled by pure-Rust Symphonia.
fn decode_via_os_media_tool(path: &Path) -> Result<DecodedAudio> {
    use std::process::Command;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_dir = std::env::temp_dir();
    let tmp_wav = tmp_dir.join(format!("rlyno_voice_dec_{stamp}.wav"));
    let tmp_m4a = tmp_dir.join(format!("rlyno_voice_dec_{stamp}.m4a"));

    let cleanup = |wav: &Path, m4a: &Path| {
        let _ = std::fs::remove_file(wav);
        let _ = std::fs::remove_file(m4a);
    };

    #[cfg(target_os = "macos")]
    {
        // 1. Direct CoreAudio conversion (`afconvert` handles audio-only MP4/M4A/CAF/3GP)
        let direct_ok = Command::new("/usr/bin/afconvert")
            .args(["-f", "WAVE", "-d", "LEF32"])
            .arg(path)
            .arg(&tmp_wav)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);

        if !direct_ok {
            // 2. Video+Audio MP4/MOV container -> extract audio track via AVFoundation `avconvert`
            let av_ok = Command::new("/usr/bin/avconvert")
                .arg("--source")
                .arg(path)
                .args(["--preset", "PresetAppleM4A", "--output"])
                .arg(&tmp_m4a)
                .arg("--replace")
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);

            if av_ok {
                let _ = Command::new("/usr/bin/afconvert")
                    .args(["-f", "WAVE", "-d", "LEF32"])
                    .arg(&tmp_m4a)
                    .arg(&tmp_wav)
                    .output();
            }
        }
    }

    if !tmp_wav.exists() {
        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-v", "error", "-y", "-vn", "-i"])
            .arg(path)
            .args(["-f", "wav", "-acodec", "pcm_f32le"])
            .arg(&tmp_wav);
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let _ = cmd.output();
    }

    if !tmp_wav.exists() {
        cleanup(&tmp_wav, &tmp_m4a);
        return Err(anyhow!(
            "Codec di dalam berkas MP4 tidak didukung secara langsung (pasang ffmpeg jika di Windows)"
        ));
    }

    let decoded = decode_via_symphonia(&tmp_wav);
    cleanup(&tmp_wav, &tmp_m4a);
    decoded
}

fn encode_mp4_aac_file(path: &Path, channels: &[Vec<f32>], sample_rate: u32) -> Result<()> {
    use std::process::Command;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_wav = std::env::temp_dir().join(format!("rlyno_voice_enc_{stamp}.wav"));
    let wav_bytes = encode_wav_to_bytes(channels, sample_rate, BitDepth::Int24)?;
    std::fs::write(&tmp_wav, wav_bytes)?;

    let mut encoded_ok = false;

    // Windows: encoder AAC bawaan (Media Foundation), tanpa ffmpeg.
    #[cfg(target_os = "windows")]
    {
        let aac_sr = crate::win_aac::aac_sample_rate(sample_rate);
        let prepared: Vec<Vec<f32>> = crate::win_aac::prepare_for_aac(channels)
            .iter()
            .map(|ch| crate::dsp::resample_channel(ch, sample_rate, aac_sr))
            .collect();
        match crate::win_aac::encode_aac_mp4(path, &prepared, aac_sr) {
            Ok(()) => {
                let _ = std::fs::remove_file(&tmp_wav);
                return Ok(());
            }
            Err(e) => eprintln!("[RLYNO-Voice] Media Foundation AAC gagal, coba ffmpeg: {e}"),
        }
    }

    #[cfg(target_os = "macos")]
    {
        if let Ok(out) = Command::new("/usr/bin/afconvert")
            .args(["-f", "mp4f", "-d", "aac"])
            .arg(&tmp_wav)
            .arg(path)
            .output()
        {
            encoded_ok = out.status.success();
        }
    }

    if !encoded_ok {
        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-v", "error", "-y", "-i"])
            .arg(&tmp_wav)
            .args(["-c:a", "aac", "-b:a", "192k"])
            .arg(path);
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        if let Ok(out) = cmd.output() {
            encoded_ok = out.status.success();
        }
    }

    let _ = std::fs::remove_file(&tmp_wav);
    if !encoded_ok {
        return Err(anyhow!(
            "Gagal menyimpan sebagai MP4/M4A di komputer ini. Pilih format WAV atau FLAC di \"Pilihan Simpan\", lalu simpan lagi."
        ));
    }
    Ok(())
}
