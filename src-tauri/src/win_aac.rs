//! Native AAC-in-MP4 encoding on Windows through Media Foundation.
//!
//! Windows 10/11 ship an AAC encoder MFT, so saving MP4/M4A needs no ffmpeg. (Windows "N" editions
//! lack it unless the Media Feature Pack is installed; the caller falls back to ffmpeg there.)
//!
//! The encoder accepts 16-bit PCM at 44.1 or 48 kHz with 1 or 2 channels, so the caller prepares
//! audio with [`prepare_for_aac`] first.

use anyhow::{anyhow, Result};
use std::path::Path;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

/// MF_SDK_VERSION (0x0002) << 16 | MF_API_VERSION (0x0070).
const MF_VERSION_VALUE: u32 = 0x0002_0070;
/// 192 kbit/s — the highest bitrate the Windows AAC encoder accepts.
const AAC_BYTES_PER_SECOND: u32 = 24_000;
/// 100-ns units per second (Media Foundation time base).
const HNS_PER_SECOND: i64 = 10_000_000;

/// Sample rate the Windows AAC encoder will accept for `requested`.
pub fn aac_sample_rate(requested: u32) -> u32 {
    if requested == 44_100 {
        44_100
    } else {
        48_000
    }
}

/// Downmix anything wider than stereo to stereo (the encoder takes 1 or 2 channels).
pub fn prepare_for_aac(channels: &[Vec<f32>]) -> Vec<Vec<f32>> {
    if channels.len() <= 2 {
        return channels.to_vec();
    }
    let frames = channels[0].len();
    let mut left = vec![0.0f32; frames];
    let mut right = vec![0.0f32; frames];
    for (i, ch) in channels.iter().enumerate() {
        let target = if i % 2 == 0 { &mut left } else { &mut right };
        for (t, s) in target.iter_mut().zip(ch.iter()) {
            *t += *s;
        }
    }
    let half = (channels.len() as f32 / 2.0).max(1.0);
    for s in left.iter_mut().chain(right.iter_mut()) {
        *s /= half;
    }
    vec![left, right]
}

struct ComGuard(bool);
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

struct MfGuard;
impl Drop for MfGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
        }
    }
}

fn audio_type(
    subtype: &windows::core::GUID,
    sample_rate: u32,
    channels: u32,
    avg_bytes: u32,
) -> windows::core::Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, sample_rate)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels)?;
        t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, avg_bytes)?;
        Ok(t)
    }
}

/// Encode `channels` (1 or 2, at 44.1 or 48 kHz) to an AAC `.mp4`/`.m4a` file at `path`.
pub fn encode_aac_mp4(path: &Path, channels: &[Vec<f32>], sample_rate: u32) -> Result<()> {
    let ch_count = channels.len();
    if ch_count == 0 || ch_count > 2 {
        return Err(anyhow!("AAC encoder needs 1 or 2 channels, got {ch_count}"));
    }
    if sample_rate != 44_100 && sample_rate != 48_000 {
        return Err(anyhow!("AAC encoder needs 44.1 or 48 kHz, got {sample_rate}"));
    }
    let frames = channels[0].len();
    let block_align = (ch_count * 2) as u32;

    unsafe {
        // COM may already be initialised on this thread in another mode; that's fine.
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _com = ComGuard(hr.is_ok());
        MFStartup(MF_VERSION_VALUE, MFSTARTUP_FULL)
            .map_err(|e| anyhow!("Media Foundation tidak tersedia: {e}"))?;
        let _mf = MfGuard;

        // Force the MPEG-4 container regardless of the file extension the user typed.
        let mut attrs: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs, 1)?;
        let attrs = attrs.ok_or_else(|| anyhow!("MFCreateAttributes returned nothing"))?;
        attrs.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;

        let url = HSTRING::from(path.as_os_str());
        let writer = MFCreateSinkWriterFromURL(PCWSTR(url.as_ptr()), None, &attrs)
            .map_err(|e| anyhow!("Tidak bisa membuat file MP4: {e}"))?;

        let out_type = audio_type(&MFAudioFormat_AAC, sample_rate, ch_count as u32, AAC_BYTES_PER_SECOND)?;
        let stream = writer
            .AddStream(&out_type)
            .map_err(|e| anyhow!("Encoder AAC Windows tidak tersedia: {e}"))?;

        let in_type = audio_type(&MFAudioFormat_PCM, sample_rate, ch_count as u32, sample_rate * block_align)?;
        in_type.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, block_align)?;
        writer
            .SetInputMediaType(stream, &in_type, None)
            .map_err(|e| anyhow!("Format audio tidak diterima encoder AAC: {e}"))?;

        writer.BeginWriting()?;

        // Feed ~1 s of interleaved 16-bit PCM per sample.
        let chunk_frames = sample_rate as usize;
        let mut start = 0usize;
        while start < frames {
            let end = (start + chunk_frames).min(frames);
            let n = end - start;
            let bytes = n * block_align as usize;

            let buffer = MFCreateMemoryBuffer(bytes as u32)?;
            let mut ptr: *mut u8 = std::ptr::null_mut();
            buffer.Lock(&mut ptr, None, None)?;
            let out = std::slice::from_raw_parts_mut(ptr as *mut i16, n * ch_count);
            for f in 0..n {
                for (c, ch) in channels.iter().enumerate() {
                    let s = ch[start + f].clamp(-1.0, 1.0);
                    out[f * ch_count + c] = (s * 32_767.0).round() as i16;
                }
            }
            buffer.Unlock()?;
            buffer.SetCurrentLength(bytes as u32)?;

            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(start as i64 * HNS_PER_SECOND / sample_rate as i64)?;
            sample.SetSampleDuration(n as i64 * HNS_PER_SECOND / sample_rate as i64)?;
            writer.WriteSample(stream, &sample)?;

            start = end;
        }

        writer
            .Finalize()
            .map_err(|e| anyhow!("Gagal menyelesaikan file MP4: {e}"))?;
    }
    Ok(())
}
